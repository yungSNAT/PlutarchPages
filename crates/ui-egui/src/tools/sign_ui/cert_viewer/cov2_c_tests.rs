//! The certificate chain as a tree: the root first, each certificate under the one that issued it.

use super::*;

#[test]
fn the_chain_lists_the_root_first_with_every_branch_open() {
    let chain = Chain { len: 3 };
    assert_eq!((0..3).map(|at| chain.key(at)).collect::<Vec<_>>(), [2, 1, 0], "the signer's certificate is the last row");
    assert_eq!((chain.index_of(&0), chain.index_of(&3)), (Some(2), None));
    assert_eq!((0..3).map(|at| chain.depth(at)).collect::<Vec<_>>(), [0, 1, 2]);
    assert_eq!((0..3).map(|at| chain.has_children(at)).collect::<Vec<_>>(), [true, true, false]);
    assert!((0..3).all(|at| chain.open(at)), "no branch can be closed");
}
