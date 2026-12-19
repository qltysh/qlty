use qlty_config::{
    sources::{GitSource, GitSourceReference, SourceFetch},
    Library,
};
use std::net::TcpListener;

fn closed_local_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

#[test]
fn test_fetch_sets_git_server_timeouts() {
    let home = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    std::env::set_var("HOME", home.path());
    let source = GitSource {
        library: Library::new(home.path()).unwrap(),
        origin: format!("http://127.0.0.1:{}/source.git", closed_local_port()),
        reference: GitSourceReference::Branch("main".to_string()),
    };

    source.fetch().unwrap_err();

    let timeouts = unsafe {
        (
            git2::opts::get_server_connect_timeout_in_milliseconds().unwrap(),
            git2::opts::get_server_timeout_in_milliseconds().unwrap(),
        )
    };
    assert_eq!(timeouts, (30_000, 60_000));
}
