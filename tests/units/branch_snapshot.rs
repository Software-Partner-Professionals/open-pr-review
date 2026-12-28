use super::*;
use crate::test_git::git;

const TARGET: &str = "refs/heads/target";
const TOPIC: &str = "refs/heads/topic";
const REFS: [&str; 2] = [TARGET, TOPIC];
const CLIENT: &str = "src/client.py";
const HELPER: &str = "src/helper.py";
const EDIT: Pair<'_> = (Some(CLIENT), Some(CLIENT));
const FOUR: &[u8] = b"MAX_CALLS = 4\n";

struct Repo {
    work: TempDir,
    root: PathBuf,
    base: String,
    tip: String,
}
impl Repo {
    fn new() -> Self {
        let work = tempfile::tempdir().unwrap();
        let root = work.path().canonicalize().unwrap().join("local repository");
        fs::create_dir_all(root.join("src")).unwrap();
        let mut r = Self {
            work,
            root,
            base: String::new(),
            tip: String::new(),
        };
        r.git(&["init", "--template=", "-b", "target"]);
        r.write(CLIENT, b"call()\n");
        r.write(HELPER, FOUR);
        r.base = r.commit();
        r.git(&["switch", "-c", "topic"]);
        r.write(CLIENT, b"call(MAX_CALLS)\n");
        r.tip = r.commit();
        r
    }
    fn git(&self, args: &[&str]) -> String {
        String::from_utf8(git(&self.root, args))
            .unwrap()
            .trim()
            .to_owned()
    }
    fn write(&self, path: &str, data: &[u8]) {
        fs::write(self.root.join(path), data).unwrap();
    }
    fn remove(&self, path: &str) {
        fs::remove_file(self.root.join(path)).unwrap();
    }
    fn commit(&self) -> String {
        self.git(&["add", "--all"]);
        self.git(&["commit", "-qm", "Synthetic change"]);
        self.git(&["rev-parse", "HEAD"])
    }
    fn read(&self, pairs: &[Pair<'_>], context: &[(&str, &str)]) -> Checked<Snapshot> {
        freeze(
            &self.root,
            REFS,
            pairs,
            &context.iter().copied().collect(),
            10000,
        )
    }
    fn standard(&self) -> Checked<Snapshot> {
        self.read(&[EDIT], &[])
    }
}

#[test]
fn bytes_pins_and_checkout_independence() {
    let r = Repo::new();
    let expected = git(
        &r.root,
        &[
            "diff",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            "--full-index",
            "-M50%",
            &r.base,
            &r.tip,
            "--",
        ],
    );
    let first = r.read(&[EDIT], &[(HELPER, "head")]).unwrap();
    assert_eq!(first.patch, expected);
    assert_eq!(
        first.attachments,
        BTreeMap::from([(HELPER.to_owned(), FOUR.to_vec())])
    );
    let m = &first.metadata;
    assert_eq!(
        *m,
        json!({"target":r.base,"topic":r.tip,"merge_base":r.base,"rule":"merge-base-to-topic",
        "options":m["options"],"git_version":r.git(&["--version"])})
    );
    let mut args: Vec<_> = m["options"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s.as_str().unwrap())
        .collect();
    for opt in [
        "--no-ext-diff",
        "--no-textconv",
        "--no-color",
        "-M50%",
        "--src-prefix=a/",
        "--dst-prefix=b/",
    ] {
        assert!(args.contains(&opt));
    }
    assert!(args.iter().any(|a| a.contains("attr")));
    args.extend([r.base.as_str(), &r.tip, "--"]);
    assert_eq!(git(&r.root, &args), expected);
    r.git(&["switch", "target"]);
    r.write(HELPER, b"MAX_CALLS = 0\n");
    r.git(&["add", HELPER]);
    r.write(HELPER, b"MAX_CALLS = 3\n");
    r.write(CLIENT, b"uncommitted\n");
    r.write("private", b"untracked\n");
    let before = r.git(&["status", "--porcelain"]);
    assert_eq!(r.read(&[EDIT], &[(HELPER, "head")]).unwrap(), first);
    assert_eq!(r.git(&["status", "--porcelain"]), before);
    assert_eq!(r.git(&["symbolic-ref", "HEAD"]), TARGET);
    assert_eq!(fs::read(r.root.join(HELPER)).unwrap(), b"MAX_CALLS = 3\n");
}

#[test]
fn advancing_target_pins_a_new_comparison_even_for_the_same_bytes() {
    let r = Repo::new();
    let mut first = r.standard().unwrap();
    r.git(&["switch", "target"]);
    r.write(HELPER, b"MAX_CALLS = 2\n");
    first.metadata["target"] = json!(r.commit());
    let again = r.read(&[EDIT], &[(HELPER, "base")]).unwrap();
    assert_eq!(first.patch, again.patch);
    assert_eq!(first.metadata, again.metadata);
    assert_eq!(again.attachments[HELPER], FOUR);
}

#[test]
fn ref_change_during_read_rejects_stale_snapshot() {
    let r = Repo::new();
    let git = Git::prepare(&r.root, REFS).unwrap();
    let tips = git.tips(REFS).unwrap();
    r.git(&["update-ref", TARGET, &r.tip]);
    assert!(
        git.collect(
            REFS,
            tips,
            &[EDIT],
            &Context::from([(HELPER, "head")]),
            10000
        )
        .unwrap_err()
        .contains("tips changed")
    );
}

#[test]
fn packed_refs_and_objects_ignore_replacements() {
    let r = Repo::new();
    r.git(&["branch", "-m", "feature/nested"]);
    let read = || {
        freeze(
            &r.root,
            [TARGET, "refs/heads/feature/nested"],
            &[EDIT],
            &Context::from([(HELPER, "head")]),
            10000,
        )
        .unwrap()
    };
    let first = read();
    r.git(&["replace", &r.tip, &r.base]);
    r.git(&["pack-refs", "--all"]);
    r.git(&["repack", "-ad"]);
    assert_eq!(read(), first);
}

#[test]
fn symbolic_target_and_topic_are_rejected() {
    let r = Repo::new();
    let alias = "refs/heads/alias";
    for i in 0..2 {
        let mut refs = REFS;
        r.git(&["symbolic-ref", alias, refs[i]]);
        refs[i] = alias;
        assert_eq!(
            freeze(&r.root, refs, &[EDIT], &Context::new(), 10000).unwrap_err(),
            SYMBOLIC
        );
    }
}

#[test]
fn symbolic_topic_cannot_select_an_older_packed_commit() {
    let r = Repo::new();
    r.git(&["pack-refs", "--all"]);
    r.write(CLIENT, b"call(2)\n");
    let current = r.commit();
    let alias = "refs/heads/alias";
    r.git(&["symbolic-ref", alias, TOPIC]);
    assert_eq!(r.git(&["rev-parse", alias]), current);
    assert_eq!(r.standard().unwrap().metadata["topic"], current);
    assert_eq!(
        freeze(&r.root, [TARGET, alias], &[EDIT], &Context::new(), 10000).unwrap_err(),
        SYMBOLIC
    );
}

#[test]
fn unrelated_history() {
    let r = Repo::new();
    let other = r.git(&["commit-tree", "HEAD^{tree}", "-m", "Unrelated"]);
    r.git(&["update-ref", TARGET, &other]);
    assert!(r.standard().unwrap_err().contains("merge base"));
}

#[test]
fn two_best_merge_bases() {
    let r = Repo::new();
    r.git(&["switch", "target"]);
    r.write(HELPER, b"MAX_CALLS = 2\n");
    let other = r.commit();
    for (name, a, b) in [(TARGET, &other, &r.tip), (TOPIC, &r.tip, &other)] {
        let merge = r.git(&[
            "commit-tree",
            &format!("{a}^{{tree}}"),
            "-p",
            a,
            "-p",
            b,
            "-m",
            "Merge",
        ]);
        r.git(&["update-ref", name, &merge]);
    }
    assert_eq!(
        r.git(&["merge-base", "--all", TARGET, TOPIC])
            .lines()
            .count(),
        2
    );
    assert!(r.standard().unwrap_err().contains("merge base"));
}

#[test]
fn rename_sides_and_exact_pairing() {
    let r = Repo::new();
    let moved = "src/new helper.py";
    fs::rename(r.root.join(HELPER), r.root.join(moved)).unwrap();
    r.commit();
    let snap = r
        .read(
            &[EDIT, (Some(HELPER), Some(moved))],
            &[(HELPER, "base"), (moved, "head")],
        )
        .unwrap();
    for path in [HELPER, moved] {
        assert_eq!(snap.attachments[path], FOUR);
    }
    assert!(
        String::from_utf8(snap.patch)
            .unwrap()
            .contains("rename from src/helper.py\nrename to src/new helper.py\n")
    );
    for wrong in [
        vec![EDIT],
        vec![EDIT, (None, Some(moved))],
        vec![EDIT, (Some(HELPER), None)],
        vec![EDIT, (Some(HELPER), None), (None, Some(moved))],
        vec![(Some(CLIENT), Some(moved)), (Some(HELPER), Some(CLIENT))],
    ] {
        assert!(r.read(&wrong, &[]).is_err());
    }
}

#[test]
fn rename_with_edit_and_conflicting_local_setting() {
    let r = Repo::new();
    r.git(&["update-ref", TARGET, &r.tip]);
    let moved = "src/new.py";
    fs::rename(r.root.join(CLIENT), r.root.join(moved)).unwrap();
    r.write(moved, b"call(MAX_CALLS)\nagain()\n");
    r.commit();
    r.git(&["config", "diff.renames", "false"]);
    let text =
        String::from_utf8(r.read(&[(Some(CLIENT), Some(moved))], &[]).unwrap().patch).unwrap();
    assert!(text.contains("rename from src/client.py\nrename to src/new.py\n"));
    assert!(text.contains("+again()\n"));
}

#[test]
fn addition_deletion_and_exact_blob_bytes() {
    let r = Repo::new();
    r.remove(HELPER);
    let added = "src/-new[1]";
    let data = b"read\r\nwithout a trailing newline";
    r.write(added, data);
    r.commit();
    let snap = r
        .read(
            &[EDIT, (Some(HELPER), None), (None, Some(added))],
            &[(added, "head"), (HELPER, "base")],
        )
        .unwrap();
    assert_eq!(snap.attachments[added], data);
    assert_eq!(snap.attachments[HELPER], FOUR);
    assert!(
        String::from_utf8(snap.patch)
            .unwrap()
            .contains("+read\r\n+without a trailing newline\n")
    );
}

#[test]
fn missing_or_unapproved_inventory_fails_before_reading_contents() {
    let r = Repo::new();
    for wrong in [
        vec![],
        vec![EDIT, EDIT],
        vec![(None, None)],
        vec![EDIT, (Some(HELPER), Some(HELPER))],
    ] {
        assert!(r.read(&wrong, &[]).is_err());
    }
    r.write("denied-file", b"never disclose this content\n");
    r.commit();
    let oid = r.git(&["rev-parse", "HEAD:denied-file"]);
    r.remove(&format!(".git/objects/{}/{}", &oid[..2], &oid[2..]));
    let err = r.standard().unwrap_err();
    assert!(err.contains("inventory") && !err.contains("denied-file"));
}

#[test]
fn context_must_exist_at_the_requested_revision() {
    let r = Repo::new();
    r.remove(HELPER);
    r.commit();
    r.write(HELPER, FOUR);
    let pairs = [EDIT, (Some(HELPER), None)];
    for path in [HELPER, "src", "private", "src/*"] {
        let error = r.read(&pairs, &[(path, "head")]).unwrap_err();
        assert!(error.contains("context") && !error.contains(path));
    }
    assert_eq!(
        r.read(&pairs, &[(HELPER, "base")]).unwrap().attachments[HELPER],
        FOUR
    );
}

#[test]
fn literal_names_only_and_strict_inputs() {
    let r = Repo::new();
    for path in [
        "",
        ".",
        "../private",
        "/private",
        "src/../private",
        "src//helper.py",
        ".git/config",
        "src\\helper.py",
        "src/helper.py\0",
    ] {
        assert!(r.read(&[EDIT], &[(path, "head")]).is_err());
    }
    for bad in [
        "topic",
        "refs/tags/topic",
        "refs/heads/topic^",
        "refs/heads/topic..",
        "refs/heads/topic:file",
        "refs/heads/missing",
        "--help",
        "refs/heads/topic\0",
    ] {
        let err = freeze(&r.root, [TARGET, bad], &[EDIT], &Context::new(), 10000).unwrap_err();
        assert!(!err.contains(bad));
    }
    assert!(r.read(&[EDIT], &[(HELPER, "disk")]).is_err());
    assert!(freeze(&r.root, [TOPIC, TOPIC], &[EDIT], &Context::new(), 10000).is_err());
}

#[test]
fn size_is_combined_and_inclusive() {
    let r = Repo::new();
    let files = Context::from([(CLIENT, "base"), (HELPER, "head")]);
    let read = |limit| freeze(&r.root, REFS, &[EDIT], &files, limit);
    let first = read(10000).unwrap();
    let size = first.patch.len() + FOUR.len() + b"call()\n".len();
    assert_eq!(read(size).unwrap(), first);
    for bad in [size - 1, first.patch.len() - 1, 0] {
        assert!(read(bad).is_err());
    }
}

#[test]
fn oversized_context_is_rejected_before_streaming_its_contents() {
    let r = Repo::new();
    r.write(HELPER, &vec![b'x'; 100000]);
    r.git(&["update-ref", TARGET, &r.commit()]);
    r.write(CLIENT, b"new change\n");
    let rev = r.commit();
    let git = Git::prepare(&r.root, REFS).unwrap();
    assert_eq!(
        git.context(&rev, HELPER, 10000, |_, _| panic!("blob requested"))
            .unwrap_err(),
        "required context exceeds byte limit"
    );
    assert_eq!(
        r.read(&[EDIT], &[(HELPER, "head")]).unwrap_err(),
        "required context exceeds byte limit"
    );
}

#[test]
fn symlinks_are_never_context_or_changes() {
    let r = Repo::new();
    fs::write(r.work.path().join("outside"), b"private").unwrap();
    symlink("../outside", r.root.join("escape")).unwrap();
    symlink("..", r.root.join("dir")).unwrap();
    let pinned = r.commit();
    assert!(
        r.read(&[EDIT, (None, Some("escape")), (None, Some("dir"))], &[])
            .is_err()
    );
    r.git(&["update-ref", TARGET, &pinned]);
    r.write(CLIENT, b"new change\n");
    r.commit();
    for path in ["escape", "dir/outside"] {
        for side in ["base", "head"] {
            assert!(r.read(&[EDIT], &[(path, side)]).is_err());
        }
    }
}

#[test]
fn unapproved_object_storage_and_gitfile_are_rejected() {
    let mut r = Repo::new();
    let alternate = ".git/objects/info/alternates";
    r.write(
        alternate,
        format!("{}/private\n", r.work.path().display()).as_bytes(),
    );
    assert_eq!(r.standard().unwrap_err(), STORAGE);
    r.remove(alternate);
    let other = r.work.path().join("other");
    fs::create_dir(&other).unwrap();
    fs::write(
        other.join(".git"),
        format!("gitdir: {}\n", r.root.join(".git").display()),
    )
    .unwrap();
    r.root = other;
    assert_eq!(r.standard().unwrap_err(), STORAGE);
}

#[test]
fn reject_alternate_object_store_under_equivalent_spelling() {
    let r = Repo::new();
    let objects = r.root.join(".git/objects");
    let outside = r.work.path().join("outside");
    fs::rename(&objects, &outside).unwrap();
    fs::create_dir_all(objects.join("info")).unwrap();
    let alias = objects.join("info/alternateſ");
    fs::write(&alias, format!("{}\n", outside.display())).unwrap();
    assert!(r.standard().is_err());
}

#[test]
fn reject_pack_symlink_under_equivalent_spelling() {
    let r = Repo::new();
    let objects = r.root.join(".git/objects");
    let outside = r.work.path().join("outside");
    r.git(&["repack", "-ad"]);
    r.standard().unwrap();
    let pack = objects.join("pack");
    fs::rename(&pack, &outside).unwrap();
    symlink(&outside, objects.join("pacK")).unwrap();
    assert!(r.standard().is_err());
}

#[test]
fn loose_objects_cannot_redirect_reads() {
    let r = Repo::new();
    let oid = r.git(&["rev-parse", &format!("HEAD:{HELPER}")]);
    let dir = r.root.join(".git/objects").join(&oid[..2]);
    for path in [dir.join(&oid[2..]), dir] {
        let outside = r.work.path().join("outside");
        fs::rename(&path, &outside).unwrap();
        symlink(&outside, &path).unwrap();
        assert_eq!(r.read(&[EDIT], &[(HELPER, "head")]).unwrap_err(), STORAGE);
        fs::remove_file(&path).unwrap();
        fs::rename(outside, &path).unwrap();
    }
}

#[test]
fn attributes_config_and_environment_do_not_select_or_transform_bytes() {
    let r = Repo::new();
    r.write(".gitattributes", b"*.py -diff\n");
    r.git(&["update-ref", TARGET, &r.commit()]);
    r.write(CLIENT, b"call(FOUR)\n");
    r.commit();
    let first = r.standard().unwrap();
    assert!(
        std::str::from_utf8(&first.patch)
            .unwrap()
            .contains("+call(FOUR)\n")
    );
    r.write(".gitattributes", b"*.py diff=custom\n");
    r.git(&["add", ".gitattributes"]);
    r.write(".gitattributes", b"* -diff\n");
    fs::create_dir_all(r.root.join(".git/info")).unwrap();
    r.write(".git/info/attributes", b"* diff=custom\n");
    for (key, value) in [
        ("diff.custom.textconv", "unavailable"),
        ("diff.external", "unavailable"),
        ("diff.custom.binary", "true"),
        ("diff.noprefix", "true"),
        ("diff.context", "0"),
        ("diff.algorithm", "patience"),
        ("diff.renames", "false"),
        ("color.ui", "always"),
        (
            "core.attributesFile",
            r.root.join(".gitattributes").to_str().unwrap(),
        ),
        ("diff.orderFile", "missing"),
    ] {
        r.git(&["config", key, value]);
    }
    assert_eq!(r.standard().unwrap(), first);
    // The branch CLI test also supplies hostile environment variables in a child.
}

#[test]
fn symbolic_ref_introduced_before_recheck_cannot_reuse_packed_id() {
    let r = Repo::new();
    r.git(&["pack-refs", "--all"]);
    for (name, oid) in [(TARGET, &r.base), (TOPIC, &r.tip)] {
        let git = Git::prepare(&r.root, REFS).unwrap();
        let initial = git.tips(REFS).unwrap();
        r.git(&["update-ref", "refs/heads/other", oid]);
        r.git(&["symbolic-ref", name, "refs/heads/other"]);
        assert_eq!(
            git.collect(REFS, initial, &[EDIT], &Context::new(), 10000)
                .unwrap_err(),
            SYMBOLIC
        );
        fs::remove_file(r.root.join(".git").join(name)).unwrap();
    }
}
