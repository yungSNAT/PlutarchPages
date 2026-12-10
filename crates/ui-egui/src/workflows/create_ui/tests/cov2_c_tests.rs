//! The failing-writes files of the Reduce File Size tests refuse writes only: every other call
//! reaches the files beneath.

use super::*;

#[test]
fn failing_writes_pass_every_other_call_to_the_files_beneath() {
    let inner = Arc::new(ScriptedFiles::held().with_file("/in/notes.txt", b"plain".to_vec()));
    let files = FailingWrites { inner: inner.clone(), fails: Mutex::new(0) };
    assert_eq!(files.read(Path::new("/in/notes.txt")).unwrap(), b"plain".to_vec());
    assert_eq!(files.last_folder("create.images"), inner.last_folder("create.images"));
    assert_eq!((files.can_pick(), files.browser_saves()), (inner.can_pick(), inner.browser_saves()));
    let id = files.pick(PickRequest::open("create.images"));
    assert_eq!(inner.open(), 1);
    files.forget(id);
    assert_eq!(inner.open(), 0, "the forgotten question is gone beneath");
    let before = inner.requests().len();
    let _ = files.save(PickRequest::open("create.images"), b"%PDF".to_vec());
    assert_eq!(inner.requests().len(), before + 1, "the save was asked beneath");
}
