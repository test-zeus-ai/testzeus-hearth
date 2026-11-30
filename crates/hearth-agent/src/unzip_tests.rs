use std::io::Write as _;

use zip::write::SimpleFileOptions;

use super::*;

enum Entry<'a> {
    File(&'a str, &'a [u8]),
    Dir(&'a str),
    Link(&'a str, &'a str),
}

fn make_zip(dir: &Path, entries: &[Entry]) -> PathBuf {
    let path = dir.join("app.zip");
    let f = fs::File::create(&path).expect("create zip");
    let mut w = zip::ZipWriter::new(f);
    let opts = SimpleFileOptions::default();
    for e in entries {
        match e {
            Entry::File(name, body) => {
                w.start_file(*name, opts).expect("start file");
                w.write_all(body).expect("write");
            }
            Entry::Dir(name) => w.add_directory(*name, opts).expect("dir"),
            Entry::Link(name, target) => w.add_symlink(*name, *target, opts).expect("link"),
        }
    }
    w.finish().expect("finish");
    path
}

#[test]
fn extracts_an_app_bundle() {
    let tmp = tempfile::tempdir().expect("tmp");
    let zip = make_zip(
        tmp.path(),
        &[
            Entry::Dir("Payload/Demo.app/"),
            Entry::File("Payload/Demo.app/Info.plist", b"plist"),
            Entry::File("Payload/Demo.app/Demo", b"bin"),
            Entry::Link("Payload/Demo.app/Current", "Demo"),
        ],
    );
    let out = tmp.path().join("out");
    extract(&zip, &out).expect("extracts");
    let app = find_app_bundle(&out).expect("finds app");
    assert!(app.ends_with("Payload/Demo.app"));
    assert_eq!(fs::read(app.join("Info.plist")).expect("read"), b"plist");
    assert!(is_symlink(&app.join("Current")));
}

#[test]
fn refuses_parent_dir_entries() {
    let tmp = tempfile::tempdir().expect("tmp");
    let zip = make_zip(tmp.path(), &[Entry::File("../evil.txt", b"x")]);
    assert!(extract(&zip, &tmp.path().join("out")).is_err());
    assert!(!tmp.path().join("evil.txt").exists());
}

#[test]
fn refuses_escaping_symlinks() {
    let tmp = tempfile::tempdir().expect("tmp");
    let zip = make_zip(tmp.path(), &[Entry::Link("Demo.app/x", "../../etc")]);
    assert!(extract(&zip, &tmp.path().join("out")).is_err());
    let zip = make_zip(tmp.path(), &[Entry::Link("Demo.app/x", "/etc/passwd")]);
    assert!(extract(&zip, &tmp.path().join("out2")).is_err());
}

#[test]
fn refuses_writing_through_a_symlink() {
    let tmp = tempfile::tempdir().expect("tmp");
    // The link stays inside the root, but a later file must not be written through it.
    let zip = make_zip(
        tmp.path(),
        &[
            Entry::Dir("a/"),
            Entry::Link("b", "a"),
            Entry::File("b/f.txt", b"x"),
        ],
    );
    assert!(extract(&zip, &tmp.path().join("out")).is_err());
}

#[test]
fn safe_relative_rules() {
    assert_eq!(safe_relative("./a/b").expect("ok"), PathBuf::from("a/b"));
    assert!(safe_relative("/abs").is_err());
    assert!(safe_relative("a/../../b").is_err());
    assert!(safe_relative("").is_err());
}

#[test]
fn check_link_rules() {
    assert!(check_link(Path::new("A.app/Frameworks/x"), "../Info.plist").is_ok());
    assert!(check_link(Path::new("A.app/x"), "../../y").is_err());
    assert!(check_link(Path::new("x"), "../y").is_err());
    assert!(check_link(Path::new("x"), "").is_err());
}

#[test]
fn needs_exactly_one_app() {
    let tmp = tempfile::tempdir().expect("tmp");
    fs::create_dir_all(tmp.path().join("A.app")).expect("mk");
    fs::create_dir_all(tmp.path().join("B.app")).expect("mk");
    assert!(find_app_bundle(tmp.path()).is_err());
    let empty = tempfile::tempdir().expect("tmp");
    assert!(find_app_bundle(empty.path()).is_err());
}

#[test]
fn rejects_non_zip() {
    let tmp = tempfile::tempdir().expect("tmp");
    let p = tmp.path().join("x.zip");
    fs::write(&p, b"not a zip").expect("write");
    assert!(extract(&p, &tmp.path().join("out")).is_err());
}
