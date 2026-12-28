use std::{path::Path, process::Command};

pub fn git(repo: &Path, args: &[&str]) -> Vec<u8> {
    let mut cmd = Command::new("git");
    cmd.current_dir(repo)
        .env_clear()
        .env("PATH", "/bin:/usr/bin")
        .env("HOME", repo)
        .env("LC_ALL", "C")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_ALLOW_PROTOCOL", "")
        .env("GIT_ATTR_NOSYSTEM", "1");
    if let Some(dir) = std::env::var_os("DEVELOPER_DIR") {
        cmd.env("DEVELOPER_DIR", dir);
    }
    let out = cmd
        .args([
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "commit.gpgSign=false",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "{cmd:?} {out:?}");
    out.stdout
}
