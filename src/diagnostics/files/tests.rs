// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: TDM reserved under EU 2019/790 Art. 4(3), subject to LICENSE

use super::*;

fn fixture(dir: &Path, n: usize, modified: SystemTime, size: u64) -> PathBuf {
    let path = dir.join(format!("sovpet-20260101-0000000030-{n:06}.log"));
    let file = File::create_new(&path).unwrap();
    file.set_len(size).unwrap();
    file.set_modified(modified).unwrap();
    path
}

#[test]
fn startup_expires_both_profiles_but_only_owned_regular_files() {
    let temp = tempfile::tempdir().unwrap();
    let logs = temp.path().join("Sovpet/logs");
    let now = SystemTime::now();
    let old = now - Duration::from_secs(30 * 86_400);
    for policy in [DEBUG, RELEASE] {
        let dir = logs.join(policy.name);
        fs::create_dir_all(&dir).unwrap();
        fixture(&dir, 0, old, 12);
        fixture(&dir, 1, now - Duration::from_secs(5 * 86_400), 12);
        fs::create_dir(dir.join("sovpet-20260101-0000000030-000002.log")).unwrap();
        for name in [
            "other.log",
            "sovpet-private.log",
            "sovpet-20260101-0000000030-000002.log.bak",
            "memory.sqlite3",
        ] {
            File::create_new(dir.join(name))
                .unwrap()
                .set_modified(old)
                .unwrap();
        }
    }
    Files::new(temp.path().into())
        .append(20260101, "hello\n")
        .unwrap();
    for policy in [DEBUG, RELEASE] {
        let dir = logs.join(policy.name);
        assert!(!dir.join("sovpet-20260101-0000000030-000000.log").exists());
        assert_eq!(
            dir.join("sovpet-20260101-0000000030-000001.log").exists(),
            policy.name == "release"
        );
        assert!(dir.join("sovpet-20260101-0000000030-000002.log").is_dir());
        assert!(dir.join("other.log").exists());
        assert!(dir.join("sovpet-private.log").exists());
        assert!(
            dir.join("sovpet-20260101-0000000030-000002.log.bak")
                .exists()
        );
        assert!(dir.join("memory.sqlite3").exists());
    }
}

#[test]
fn rotation_by_size_and_day_never_overwrites_another_writer() {
    let temp = tempfile::tempdir().unwrap();
    let mut first = Files::new(temp.path().into());
    let mut second = Files::new(temp.path().into());
    first.append(20260101, &"a".repeat(MIB as usize)).unwrap();
    first.append(20260101, "second part\n").unwrap();
    let dir = temp.path().join("Sovpet/logs").join(CURRENT.name);
    let mut active = None;
    for entry in fs::read_dir(&dir).unwrap().flatten() {
        assert!(owned(entry.file_name().to_str().unwrap()));
        if entry.metadata().unwrap().len() < MIB {
            active = Some(entry.path());
        }
    }
    let active = active.unwrap();
    assert!(fs::remove_file(&active).is_err());
    second.append(20260101, "different writer\n").unwrap();
    first.append(20260102, "new day\n").unwrap();
    drop((first, second));
    assert_eq!(fs::read_to_string(active).unwrap(), "second part\n");
    assert_eq!(fs::read_dir(dir).unwrap().count(), 4);
}

#[test]
fn prunes_oldest_first_for_byte_and_file_limits() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let now = SystemTime::now();
    let oldest = fixture(dir, 0, now - Duration::from_secs(200), MIB);
    let keep = fixture(dir, 1, now, RELEASE.bytes - MIB);
    prune(dir, RELEASE, now, true);
    assert!(!oldest.exists());
    assert!(keep.exists());
    let excess = fixture(dir, 2, now - Duration::from_secs(100), 0);
    for n in 3..=MAX_FILES + 1 {
        fixture(dir, n, now, 0);
    }
    prune(dir, RELEASE, now, false);
    assert!(!excess.exists());
    assert_eq!(fs::read_dir(dir).unwrap().count(), MAX_FILES);
}

#[test]
fn unavailable_directory_does_not_overwrite_or_fall_back() {
    let temp = tempfile::tempdir().unwrap();
    let obstacle = temp.path().join("Sovpet");
    fs::write(&obstacle, "untouched").unwrap();
    assert!(
        Files::new(temp.path().into())
            .append(20260101, "test")
            .is_err()
    );
    assert_eq!(fs::read_to_string(obstacle).unwrap(), "untouched");
    assert!(crate::diagnostics::start_in("relative".into()).is_none());
}
