//! P1-AC8 / TB-2 file level: a profile activated by Seiri leaves exactly the files
//! that a user would place by hand. The token measurement is `npm run bench:token`.
#[path = "../examples/place_fixture.rs"]
#[allow(dead_code)]
mod place_fixture;
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

fn tree(root: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(root, &path, out);
            } else {
                let relative = path.strip_prefix(root).unwrap();
                out.insert(
                    relative
                        .to_string_lossy()
                        .replace(std::path::MAIN_SEPARATOR, "/"),
                    fs::read(&path).unwrap(),
                );
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

struct Temp(PathBuf);
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn activated_fixture_profiles_equal_the_hand_placed_files() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../bench/fixtures/token");
    for variant in ["lean", "all-on"] {
        let base = std::env::temp_dir().canonicalize().unwrap().join(format!(
            "seiri-equivalence-{}-{variant}",
            std::process::id()
        ));
        let _guard = Temp(base.clone());
        fs::create_dir_all(base.join("seiri")).unwrap();
        fs::create_dir_all(base.join("claude")).unwrap();
        place_fixture::activate_fixture(
            &fixtures.join(variant),
            &base.join("seiri"),
            &base.join("claude"),
        )
        .unwrap();
        assert_eq!(
            tree(&base.join("claude")),
            tree(&fixtures.join(variant)),
            "{variant}: Seiri-placed files differ from hand-placed files"
        );
    }
}
