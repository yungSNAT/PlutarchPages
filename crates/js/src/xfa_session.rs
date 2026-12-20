//! One script engine for a whole form event. Every script of the event runs on one thread
//! (with the script stack), each in a fresh JavaScript context on a fresh copy of the form as
//! the caller holds it, so scripts can't see each other's variables or objects and a script
//! that failed halfway leaves no state behind in the engine; what a script changed (up to its
//! error, when it failed) reaches the next one only through the caller, which applies the
//! effects and sends the form as it then is. Before,
//! every script also got a thread of its own and the caller rebuilt the form for each: a form
//! with hundreds of calculations spent its open-time budget on that.
//!
//! A script that runs past its time limit is abandoned on the thread and the session is dead
//! from then on. A script that fails from a fault in the engine (a panic) loses only itself:
//! the thread is replaced for the next script. On wasm there are no threads: scripts run here.

use crate::Limits;
use crate::xfa::{XfaDoc, XfaEvent, XfaNode, XfaOutcome};

/// Tests: milliseconds the engine is made to take before it is ready for a script.
#[cfg(test)]
pub(crate) static START_DELAY_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

std::thread_local! {
    static ENGINES_STARTED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// How many script engine threads the sessions made on this thread have started, for
/// diagnostics and tests: an event's scripts share one, so opening a form with hundreds of
/// calculations starts one. Per thread, so a caller counting its own events is not disturbed
/// by forms on other threads. Always 0 on wasm, where the scripts run on the caller's thread.
pub fn engines_started() -> u64 {
    ENGINES_STARTED.with(std::cell::Cell::get)
}

/// What one script run needs.
#[derive(Clone, Debug)]
pub struct Script {
    pub source: String,
    pub formcalc: bool,
    pub event: XfaEvent,
    /// The form as the caller holds it now. Send the same `Arc` while the form is unchanged:
    /// the next script then starts from the copy the last one was given, without flattening the
    /// form again.
    pub root: std::sync::Arc<XfaNode>,
    pub limits: Limits,
    pub timeout: std::time::Duration,
}

/// Run `s` here: a fresh context (JavaScript) or interpreter (FormCalc) on its copy of the
/// form. `started` is called once the engine is ready for the script (its context built), so
/// a time limit on the script runs from then, not from when it was asked for.
fn run_script(s: Script, doc: &XfaDoc, started: &dyn Fn()) -> XfaOutcome {
    // Tests make the engine slow to be ready, to see that the time isn't the script's.
    #[cfg(test)]
    let started = &|| {
        let ms = START_DELAY_MS.load(std::sync::atomic::Ordering::Relaxed);
        if ms > 0 {
            std::thread::sleep(std::time::Duration::from_millis(ms));
        }
        started();
    };
    if s.formcalc {
        // FormCalc has no engine to start: its time (and its own deadline) begins at once.
        started();
        return crate::formcalc::run_formcalc_at(&s.source, &s.event, doc, s.root, true, s.limits, Some(s.timeout));
    }
    if let Some(why) = crate::refuse(&s.source) {
        started();
        return XfaOutcome { error: Some(why), ..Default::default() };
    }
    crate::xfa::run_here(&s.source, &s.event, doc, s.root, true, s.limits, started)
}

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
    use std::time::{Duration, Instant};

    use super::{Script, run_script};
    use crate::xfa::{ENGINE_START_LIMIT, XfaDoc, XfaOutcome};

    enum Reply {
        /// The thread is up.
        Ready,
        /// The engine is ready for the script just sent: its time starts now.
        Started,
        Outcome(Box<XfaOutcome>),
    }

    /// The engine's thread, started for the first script and kept for the event.
    struct Worker {
        to: Sender<Box<Script>>,
        from: Receiver<Reply>,
    }

    /// The scripts of one event, run on one thread.
    pub struct XfaSession {
        doc: XfaDoc,
        worker: Option<Worker>,
        /// A script ran past its limit: its thread is left to it and nothing more runs.
        dead: Option<String>,
        /// How long the engine has to be ready for a script ([`ENGINE_START_LIMIT`] by default).
        start_limit: Duration,
        #[cfg(test)]
        fail_start: Option<String>,
    }

    impl XfaSession {
        pub fn new(doc: XfaDoc) -> XfaSession {
            XfaSession {
                doc,
                worker: None,
                dead: None,
                start_limit: ENGINE_START_LIMIT,
                #[cfg(test)]
                fail_start: None,
            }
        }

        /// Multiply the time the engine has to be ready for a script by `factor` (a script's
        /// own time is [`Script::timeout`]).
        pub fn with_time_scale(mut self, factor: u32) -> XfaSession {
            self.start_limit = ENGINE_START_LIMIT.saturating_mul(factor);
            self
        }

        /// Why nothing more runs, once a script was abandoned.
        pub fn dead(&self) -> Option<&str> {
            self.dead.as_deref()
        }

        /// The thread, started now when there is none (the first script, or after one failed
        /// with a fault in the engine). `Err`: it could not start.
        fn worker(&mut self) -> Result<&mut Worker, String> {
            #[cfg(test)]
            if let Some(why) = self.fail_start.take() {
                return Err(why);
            }
            if self.worker.is_none() {
                let (to, inbox) = channel::<Box<Script>>();
                let (reply, from) = channel::<Reply>();
                let doc = self.doc.clone();
                let spawned = std::thread::Builder::new().name("pdfcraft-xfa-session".into()).stack_size(crate::SCRIPT_STACK).spawn(move || {
                    crate::xfa::warm_up();
                    // The caller is gone when a send fails: nothing to report then.
                    let _ = reply.send(Reply::Ready);
                    while let Ok(s) = inbox.recv() {
                        let started = reply.clone();
                        let o = run_script(*s, &doc, &move || {
                            let _ = started.send(Reply::Started);
                        });
                        let _ = reply.send(Reply::Outcome(Box::new(o)));
                    }
                });
                let _ = spawned.map_err(|e| format!("the script engine could not start: {e}"))?;
                super::ENGINES_STARTED.with(|n| n.set(n.get().saturating_add(1)));
                wait_ready(&from, self.start_limit)?;
                self.worker = Some(Worker { to, from });
            }
            self.worker.as_mut().ok_or_else(|| "the script engine is not running".into())
        }

        /// Run one script, waiting at most its `timeout` from when the engine is ready for it
        /// (the engine itself gets [`ENGINE_START_LIMIT`] to be ready, unless
        /// [`XfaSession::with_time_scale`] changed it); past that it is abandoned on its thread
        /// and the session is dead.
        pub fn run(&mut self, script: Script) -> XfaOutcome {
            let abandoned = |why: String| XfaOutcome { error: Some(why), abandoned: true, ..Default::default() };
            let failed = |why: String| XfaOutcome { error: Some(why), ..Default::default() };
            if let Some(why) = &self.dead {
                return abandoned(why.clone());
            }
            let timeout = script.timeout;
            let start_limit = self.start_limit;
            let worker = match self.worker() {
                Ok(w) => w,
                Err(why) => return failed(why),
            };
            if worker.to.send(Box::new(script)).is_err() {
                // The thread is gone (a fault in the engine): the next script gets a new one.
                self.worker = None;
                return failed("the script engine stopped with an internal error".into());
            }
            // The engine's start, then the script's own time.
            let (mut running, mut limit) = (false, start_limit);
            let mut deadline = Instant::now().checked_add(limit);
            loop {
                let left = deadline.map_or(limit, |d| d.saturating_duration_since(Instant::now()));
                match worker.from.recv_timeout(left) {
                    Ok(Reply::Outcome(o)) => {
                        // A FormCalc script its own clock stopped reports as abandoned: the
                        // session ends as it does when the wait runs out first.
                        if o.abandoned {
                            self.dead = o.error.clone();
                            self.worker = None;
                        }
                        return *o;
                    }
                    Ok(Reply::Started) => {
                        // A second call changes nothing: the script's time has already begun.
                        if !running {
                            (running, limit) = (true, timeout);
                            deadline = Instant::now().checked_add(limit);
                        }
                    }
                    // Not expected here: wait on for the outcome.
                    Ok(Reply::Ready) => continue,
                    Err(RecvTimeoutError::Timeout) => {
                        let why = if running {
                            format!("the script ran longer than {:.1} s and was abandoned", timeout.as_secs_f64())
                        } else {
                            format!("the script engine took longer than {:.0} s to start", start_limit.as_secs_f64())
                        };
                        self.dead = Some(why.clone());
                        // Dropping the sender ends the thread's loop once the script is done.
                        self.worker = None;
                        return abandoned(why);
                    }
                    Err(RecvTimeoutError::Disconnected) => {
                        self.worker = None;
                        return failed("the script stopped with an internal error".into());
                    }
                }
            }
        }
    }

    fn wait_ready(from: &std::sync::mpsc::Receiver<Reply>, start_limit: Duration) -> Result<(), String> {
        match from.recv_timeout(start_limit) {
            Ok(Reply::Ready) => Ok(()),
            Ok(_) => Err("the script engine answered out of turn".into()),
            Err(RecvTimeoutError::Timeout) => Err(format!("the script engine took longer than {:.0} s to start", start_limit.as_secs_f64())),
            Err(RecvTimeoutError::Disconnected) => Err("the script engine stopped with an internal error".into()),
        }
    }

    #[cfg(test)]
    mod cov_tests {
        use super::*;
        use crate::xfa::{XfaEvent, XfaNode};
        use std::sync::{Arc, mpsc};

        fn dummy_script(timeout: Duration) -> Script {
            Script {
                source: "1".into(),
                formcalc: false,
                event: XfaEvent::default(),
                root: Arc::new(XfaNode::default()),
                limits: crate::Limits::default(),
                timeout,
            }
        }

        #[test]
        fn formcalc_deadline_retires_the_worker_before_the_session_wait_expires() {
            let (to, inbox) = mpsc::channel();
            let (reply, from) = mpsc::channel();
            let mut session = XfaSession::new(XfaDoc::default());
            session.worker = Some(Worker { to, from });
            let deadline = XfaOutcome { abandoned: true, error: Some("FormCalc deadline".into()), ..Default::default() };
            reply.send(Reply::Started).unwrap();
            reply.send(Reply::Outcome(Box::new(deadline))).unwrap();

            let outcome = session.run(dummy_script(Duration::from_secs(1)));
            assert!(outcome.abandoned);
            assert_eq!(outcome.error.as_deref(), Some("FormCalc deadline"));
            assert_eq!(session.dead(), Some("FormCalc deadline"));
            assert!(session.worker.is_none());
            assert!(inbox.try_recv().is_ok());

            let next = session.run(dummy_script(Duration::from_secs(1)));
            assert!(next.abandoned);
            assert_eq!(next.error, outcome.error);
            assert!(session.worker.is_none());
        }

        #[test]
        fn wait_ready_and_session_worker_error_paths() {
            // wait_ready: Ready, unexpected reply, Timeout, Disconnected (lines 144, 146, 148)
            let (tx, rx) = mpsc::channel();
            tx.send(Reply::Ready).unwrap();
            assert!(wait_ready(&rx, Duration::from_secs(1)).is_ok());
            tx.send(Reply::Started).unwrap();
            assert!(wait_ready(&rx, Duration::from_secs(1)).is_err());
            assert!(wait_ready(&rx, Duration::ZERO).is_err());
            drop(tx);
            assert!(wait_ready(&rx, Duration::from_secs(1)).is_err());

            // worker() returning Err -> failed() (lines 161, 169)
            let mut s0 = XfaSession::new(XfaDoc::default());
            s0.fail_start = Some("injected startup failure".into());
            let o0 = s0.run(dummy_script(Duration::from_secs(1)));
            assert_eq!(o0.error.as_deref(), Some("injected startup failure"));
            assert!(!o0.abandoned);
            assert!(s0.worker.is_none());
            assert!(s0.dead().is_none());

            // worker.to.send failing -> dropped inbox (lines 173, 174)
            let (to, inbox) = mpsc::channel();
            drop(inbox);
            let (_rep_tx, from) = mpsc::channel();
            let mut s1 = XfaSession::new(XfaDoc::default());
            s1.worker = Some(Worker { to, from });
            let o1 = s1.run(dummy_script(Duration::from_secs(1)));
            assert!(o1.error.is_some());

            // Reply::Ready (199), duplicate Reply::Started (196), then Outcome
            let (to, _inbox) = mpsc::channel();
            let (rep_tx, from) = mpsc::channel();
            rep_tx.send(Reply::Ready).unwrap();
            rep_tx.send(Reply::Started).unwrap();
            rep_tx.send(Reply::Started).unwrap();
            rep_tx.send(Reply::Outcome(Box::default())).unwrap();
            let mut s2 = XfaSession::new(XfaDoc::default());
            s2.worker = Some(Worker { to, from });
            let o2 = s2.run(dummy_script(Duration::from_secs(1)));
            assert!(o2.error.is_none());

            // Timeout before Reply::Started (line 204)
            let (to, _inbox) = mpsc::channel();
            let (_rep_tx, from) = mpsc::channel();
            let mut s3 = XfaSession::new(XfaDoc::default());
            s3.start_limit = Duration::from_millis(1);
            s3.worker = Some(Worker { to, from });
            let o3 = s3.run(dummy_script(Duration::from_secs(1)));
            assert!(o3.abandoned);

            // Disconnected during run() (lines 212, 213)
            let (to, _inbox) = mpsc::channel();
            let (rep_tx, from) = mpsc::channel();
            drop(rep_tx);
            let mut s4 = XfaSession::new(XfaDoc::default());
            s4.worker = Some(Worker { to, from });
            let o4 = s4.run(dummy_script(Duration::from_secs(1)));
            assert!(o4.error.is_some());
        }
    }
}

#[cfg(target_arch = "wasm32")]
mod native {
    use super::{Script, run_script};
    use crate::xfa::{XfaDoc, XfaOutcome};

    /// The scripts of one event, run here (no threads on wasm: a script's own limits bound it).
    pub struct XfaSession {
        doc: XfaDoc,
    }

    impl XfaSession {
        pub fn new(doc: XfaDoc) -> XfaSession {
            XfaSession { doc }
        }

        /// No engine to start on wasm: nothing to scale.
        pub fn with_time_scale(self, _factor: u32) -> XfaSession {
            self
        }

        pub fn dead(&self) -> Option<&str> {
            None
        }

        pub fn run(&mut self, script: Script) -> XfaOutcome {
            run_script(script, &self.doc, &|| {})
        }
    }

    impl Drop for XfaSession {
        /// The scripts ran on this thread: the form they started from is let go of with the
        /// event (on other targets it goes with the session's thread).
        fn drop(&mut self) {
            crate::xfa::forget_base();
        }
    }
}

pub use native::XfaSession;

#[cfg(test)]
mod fork_tests;
