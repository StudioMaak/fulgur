use std::path::Path;
use std::process::{Command, Output};
use tempfile::TempDir;

const HTML: &str = "<html><body><h1 id=top>Info</h1><p>Hello</p></body></html>";

fn run_cli(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_fulgur"))
        .current_dir(dir)
        .args(args)
        .output()
        .expect("spawn fulgur")
}

fn input() -> TempDir {
    let dir = TempDir::new().unwrap();
    std::fs::write(dir.path().join("in.html"), HTML).unwrap();
    dir
}

#[test]
fn information_needs_the_raikiri_engine() {
    let dir = input();
    for option in [&["--info", "out.json"][..], &["--embed-info"]] {
        let args = [&["render", "in.html", "-o", "out.pdf"], option].concat();
        let out = run_cli(dir.path(), &args);
        assert!(!out.status.success());
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(stderr.contains("--engine raikiri"), "{stderr}");
        assert!(!dir.path().join("out.pdf").exists());
    }
}

#[cfg(feature = "raikiri")]
#[test]
fn information_is_written_attached_and_removed() {
    let dir = input();
    let ok = |args: &[&str]| {
        let out = run_cli(dir.path(), args);
        let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(out.status.success(), "{args:?}: {stderr}");
        String::from_utf8(out.stdout).unwrap()
    };
    ok(&[
        "render",
        "in.html",
        "--engine",
        "raikiri",
        "--info",
        "out.json",
        "--embed-info",
        "-o",
        "out.pdf",
    ]);
    let json = std::fs::read_to_string(dir.path().join("out.json")).unwrap();
    let info: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(info["page_count"], 1);
    assert_eq!(info["elements"][0]["id"], "top");
    assert_eq!(info["headings"][0]["text"], "Info");
    assert_eq!(ok(&["info", "out.pdf"]).trim(), json);

    ok(&["info", "out.pdf", "--remove", "out.pdf"]);
    let out = run_cli(dir.path(), &["info", "out.pdf"]);
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("no render information"), "{stderr}");
}
