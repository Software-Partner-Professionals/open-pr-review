use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

pub fn load(path: impl AsRef<Path>) -> Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

pub fn install(dir: &Path) -> PathBuf {
    let root = dir.join("review-loop");
    fs::create_dir_all(root.join("bin")).unwrap();
    fs::create_dir_all(root.join("references")).unwrap();
    for name in ["SKILL.md", "references/roles.json"] {
        fs::write(
            root.join(name),
            fs::read(Path::new("review-loop").join(name)).unwrap(),
        )
        .unwrap();
    }
    let exe = root.join("bin/review-loop");
    fs::copy(env!("CARGO_BIN_EXE_review-loop"), &exe).unwrap();
    exe
}

pub fn invoke(cmd: &mut Command, code: i32) -> Value {
    let out = cmd.output().unwrap();
    assert_eq!(out.status.code(), Some(code), "{cmd:?} {out:?}");
    let (data, empty) = if code == 2 {
        (&out.stderr, &out.stdout)
    } else {
        (&out.stdout, &out.stderr)
    };
    assert!(empty.is_empty(), "{out:?}");
    let result: Value = serde_json::from_slice(data).unwrap();
    if code == 2 {
        assert_eq!(result["attempts"], 0);
    }
    result
}
