mod common;

use tinygit::{ende::Encode, storage::index::Index};

#[test]
fn index_read_with_extensions() {
    let (repo, _dir) = include_repo!("fixtures/repos/repo-10.tar");

    let index = repo.store.index().expect("should be able to parse index");

    assert_eq!(index.entries().count(), 1);
    let entry = index.entries().next().expect("should have one entry");
    assert_eq!(entry.path_name, "mmfmff");
    assert!(!index.has_unsupported_extensions());

    let mut encoded = Vec::new();
    index.encode(&mut encoded).unwrap();
    let rewritten = Index::from_bytes("index".into(), &encoded).unwrap();
    assert!(rewritten.entries().eq(index.entries()));
}
