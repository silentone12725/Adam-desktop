//! What keeps tokens private: curl reads them from its standard input, private files are written whole and for this
//! user only, and folders found by walking upward are trusted only when nobody else can write them.

use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::process::Command;

use super::*;

#[test]
fn curl_config_quotes_values_and_keeps_a_header_on_one_line() {
    let got = curl_config(&[
        ("header", "A: \"q\" \\ b\r\nInjected: 1".to_owned()),
        ("data", "one\ntwo\r".to_owned()),
    ]);
    assert_eq!(
        got,
        "header = \"A: \\\"q\\\" \\\\ bInjected: 1\"\ndata = \"one\\ntwo\\r\"\n"
    );
}

#[test]
fn secrets_go_to_curl_on_stdin_and_not_on_its_command_line() {
    // A stand-in for curl that reports its arguments, then what it was given to read.
    let mut c = Command::new("sh");
    c.args(["-c", "printf '%s\\n' \"$@\"; echo ---; cat", "sh"]);
    let out = curl_private(&mut c, &account_headers("dev-secret", "user-secret")).expect("runs");
    let text = String::from_utf8(out.stdout).unwrap();
    let (args, stdin) = text.split_once("---\n").unwrap();
    assert_eq!(args, "-K\n-\n");
    assert!(
        stdin.contains("Bearer dev-secret") && stdin.contains("Music-User-Token: user-secret"),
        "{stdin}"
    );
}

#[test]
fn curl_sends_the_headers_it_read_exactly() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/x", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let (mut c, _) = listener.accept().unwrap();
        let mut head = Vec::new();
        let mut chunk = [0u8; 1024];
        while !head.windows(4).any(|w| w == b"\r\n\r\n") {
            let n = c.read(&mut chunk).unwrap();
            assert!(n > 0);
            head.extend_from_slice(&chunk[..n]);
        }
        c.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
            .unwrap();
        String::from_utf8(head).unwrap()
    });
    let mut c = Command::new("curl");
    c.args(["-s", "--max-time", "10", "--noproxy", "*"]).arg(url);
    let out = curl_private(&mut c, &account_headers("a\"b\\c", "u")).expect("runs");
    assert_eq!(out.stdout, b"ok");
    let head = server.join().unwrap();
    assert!(
        head.contains("Authorization: Bearer a\"b\\c\r\n") && head.contains("Music-User-Token: u\r\n"),
        "{head}"
    );
}

#[test]
fn a_private_file_is_replaced_whole_and_a_failed_write_leaves_nothing() {
    let dir = std::env::temp_dir().join(format!("adam-private-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("prefs.json");
    write_private(&file, b"one").unwrap();
    write_private(&file, b"two").unwrap();
    assert_eq!(std::fs::read(&file).unwrap(), b"two");
    assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
    // A folder cannot be replaced by a file: the temporary copy is removed.
    std::fs::create_dir(dir.join("taken")).unwrap();
    std::fs::write(dir.join("taken/x"), b"x").unwrap();
    assert!(write_private(&dir.join("taken"), b"no").is_err());
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2, "no temporary file stays");
    assert!(write_private(&dir.join("missing/f"), b"no").is_err());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_folder_others_can_write_is_not_trusted() {
    let dir = std::env::temp_dir().join(format!("adam-ours-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mode = |m: u32| std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(m)).unwrap();
    mode(0o700);
    assert!(ours(&dir));
    mode(0o777);
    assert!(!ours(&dir));
    mode(0o700);
    assert!(!ours(&dir.join("missing")));
    let _ = std::fs::remove_dir_all(dir);
}
