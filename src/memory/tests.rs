// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: TDM reserved under EU 2019/790 Art. 4(3), subject to LICENSE

use super::*;
use serde_json::json;
use std::fs;

const START: i64 = 1_800_000_000;

fn picks(user: &str, kind: &str, topic: &str, text: &str) -> Vec<Candidate> {
    candidates(user, &json!([{"kind":kind,"topic":topic,"text":text}]))
}

fn learn(text: &str) -> Change {
    Change::Learn(picks(text, "preference", "咖啡", text))
}

#[test]
fn history_keeps_whole_completed_turns_with_two_limits() {
    let mut h = History::default();
    for i in 0..8 {
        h.push(format!("问{i}"), "答".into());
    }
    assert_eq!(h.turns().len(), 6);
    assert_eq!(h.turns()[0].0, "问2");
    h.push("问".repeat(2000), "答".repeat(2000));
    assert_eq!(h.turns().len(), 1);
    h.push("查询".into(), "收到".into());
    assert_eq!(h.turns().len(), 1);
    h.push("我的密码是 abc".into(), "不记".into());
    assert_eq!(h.turns().len(), 1);
    assert_eq!(h.turns()[0].0, "查询");
}

#[test]
fn extraction_requires_current_complete_explicit_unsensitive_statements() {
    let text = "我不喝咖啡";
    for user in [
        "我不喝茶",
        "今天我不喝咖啡",
        "他说我不喝咖啡",
        "假如我不喝咖啡",
        "我不喝咖啡，别记住",
        "我不喝咖啡？",
        "我不喝咖啡，密码是 abc",
    ] {
        assert!(picks(user, "preference", "咖啡", text).is_empty(), "{user}");
    }
    assert!(picks(text, "preference", "牛奶", text).is_empty());
    assert!(picks(text, "admin", "咖啡", text).is_empty());
    for bad in [
        "我朋友喜欢咖啡",
        "我不确定我喜欢咖啡",
        "我喜欢咖啡但过敏",
        "我喜欢咖啡，住在一楼",
        "我喜欢咖啡，别保存",
        "我喜欢咖啡，别存这条",
        "我喜欢咖啡，这几天是这样",
    ] {
        assert!(picks(bad, "preference", "咖啡", bad.split('，').next().unwrap()).is_empty());
    }
    let data = json!([
        {"kind":"preference","topic":"咖啡","text":text},
        {"kind":"name","topic":"称呼","text":"叫我小王"},
        {"kind":"style","topic":"回答","text":"我喜欢短回答"},
    ]);
    assert_eq!(
        candidates("我不喝咖啡。叫我小王，我喜欢短回答。", &data).len(),
        2
    );
}

#[test]
fn opt_in_conflicts_corrections_and_deletion_survive_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::test(dir.path());
    let read = || {
        Store::test(dir.path())
            .apply(0, Change::Read, START)
            .unwrap()
    };
    assert!(!read().enabled);
    assert_eq!(dir.path().read_dir().unwrap().count(), 0);
    let write = |op| store.apply(read().revision, op, START).unwrap();
    let on = write(Change::Enable(true));
    assert!(store.current(on.revision));
    write(learn("我不喝咖啡"));
    write(learn("我不喝咖啡"));
    let b = read();
    assert_eq!(b.facts.len(), 1);
    assert_eq!(b.recall("咖啡喝吗？", START), ["我不喝咖啡"]);
    assert!(b.recall("Rust 编译出错了", START).is_empty());
    assert_eq!(b.recall("困了喝点啥？", START), ["我不喝咖啡"]);
    assert!(b.recall("我不想改代码了", START).is_empty());
    let b = write(learn("我很喜欢咖啡"));
    assert_eq!(b.facts[0].text, "我不喝咖啡");
    assert_eq!(b.facts[0].pending.as_deref(), Some("我很喜欢咖啡"));
    assert!(b.recall("咖啡", START).is_empty());
    write(Change::Resolve("咖啡".into(), false));
    assert_eq!(read().facts[0].text, "我不喝咖啡");
    write(learn("我喜欢咖啡"));
    write(Change::Resolve("咖啡".into(), true));
    assert_eq!(read().facts[0].text, "我喜欢咖啡");
    write(Change::Edit("咖啡".into(), "只喝低因咖啡".into()));
    let old = read();
    assert_eq!(old.facts[0].source, "手动纠正");
    write(Change::Enable(false));
    assert!(!store.current(old.revision));
    assert!(read().recall("咖啡", START).is_empty());
    assert_eq!(read().facts[0].text, "只喝低因咖啡");
    assert!(
        store
            .apply(read().revision, learn("我喜欢咖啡"), START)
            .is_err()
    );
    write(Change::Enable(true));
    let old = read();
    write(Change::Delete("咖啡".into()));
    assert!(
        store
            .apply(old.revision, learn("我喜欢咖啡"), START)
            .is_err()
    );
    assert!(read().facts.is_empty());
}

#[test]
fn same_turn_deduplication_and_project_refresh_respect_retention() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::test(dir.path());
    let b = store.apply(0, Change::Enable(true), START).unwrap();
    let text = "我在维护 Sovpet 项目";
    let items = json!([
        {"kind":"project","topic":"Sovpet","text":text},
        {"kind":"project","topic":"维护","text":text}
    ]);
    let learn = || Change::Learn(candidates(text, &items));
    let b = store.apply(b.revision, learn(), START).unwrap();
    assert_eq!(b.facts.len(), 1);
    let refresh = START + PROJECT_TTL - 1;
    let b = store.apply(b.revision, learn(), refresh).unwrap();
    assert_eq!(b.facts[0].updated, refresh);
    assert_eq!(b.recall("Sovpet", refresh + 1), [text]);
    let other = "我喜欢 Sovpet";
    let change = Change::Learn(picks(other, "preference", "Sovpet", other));
    let b = store.apply(b.revision, change, refresh + 1).unwrap();
    assert_eq!(b.facts.len(), 1);
    assert!(b.facts[0].pending.is_none());
    assert!(b.recall("Sovpet", refresh + PROJECT_TTL).is_empty());
}

#[test]
fn project_expiry_export_and_clear_have_distinct_scopes() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::test(dir.path());
    let mut b = store.apply(0, Change::Enable(true), START).unwrap();
    let text = "我在开发 Sovpet";
    b = store
        .apply(
            b.revision,
            Change::Learn(picks(text, "project", "Sovpet", text)),
            START,
        )
        .unwrap();
    b = store.apply(b.revision, learn("我不喝咖啡"), START).unwrap();
    assert_eq!(b.recall("sovpet", START + PROJECT_TTL - 1), [text]);
    assert!(b.recall("sovpet", START + PROJECT_TTL).is_empty());
    b = store.apply(b.revision, Change::Export, START).unwrap();
    let export = dir.path().join(format!("memory-export-{START}.json"));
    assert!(store.apply(b.revision, Change::Export, START).is_err());
    b = store
        .apply(b.revision, Change::Read, START + PROJECT_TTL)
        .unwrap();
    assert_eq!(b.facts.len(), 1);
    b = store
        .apply(b.revision, Change::Clear, START + PROJECT_TTL)
        .unwrap();
    assert!(b.enabled && b.facts.is_empty());
    let rows: Vec<serde_json::Value> = serde_json::from_slice(&fs::read(export).unwrap()).unwrap();
    assert_eq!(rows.len(), 2);
}

#[test]
fn limit_preserves_existing_facts_and_allows_conflict_resolution() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::test(dir.path());
    let mut b = store.apply(0, Change::Enable(true), START).unwrap();
    for i in 0..=LIMIT {
        let topic = format!("品种{i}");
        let text = format!("我喜欢喝{topic}");
        b = store
            .apply(
                b.revision,
                Change::Learn(picks(&text, "preference", &topic, &text)),
                START,
            )
            .unwrap();
    }
    assert_eq!(b.facts.len(), LIMIT);
    assert!(!b.facts.iter().any(|f| f.topic == format!("品种{LIMIT}")));
    let new = "我不喝品种0";
    let old = "我喜欢喝品种0";
    b = store
        .apply(
            b.revision,
            Change::Learn(picks(new, "preference", "不喝品种0", new)),
            START,
        )
        .unwrap();
    let fact = b.facts.iter().find(|f| f.topic == "品种0").unwrap();
    assert_eq!(fact.text, old);
    assert_eq!(fact.pending.as_deref(), Some(new));
    let mut history = History::default();
    history.push(new.into(), "好".into());
    history.push("上次呢".into(), old.into());
    history.push("无关问题".into(), "另一轮".into());
    assert_eq!(history.snapshot(&b).turns().len(), 1);
    b = store
        .apply(b.revision, Change::Resolve("品种0".into(), true), START)
        .unwrap();
    assert!(b.facts.iter().any(|f| f.text == new));
}

#[test]
fn relevant_only_five_and_explicit_topic_wins_over_recency() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::test(dir.path());
    let mut b = store.apply(0, Change::Enable(true), START).unwrap();
    for (n, topic) in ["咖啡", "黑茶", "抹茶", "可乐", "雪碧", "乌龙茶", "果汁"]
        .iter()
        .enumerate()
    {
        let text = format!("我喜欢喝{topic}");
        b = store
            .apply(
                b.revision,
                Change::Learn(picks(&text, "preference", topic, &text)),
                START + n as i64,
            )
            .unwrap();
    }
    let selected = b.recall("喝什么，咖啡？", START + 7);
    assert_eq!(selected.len(), 5);
    assert_eq!(selected[0], "我喜欢喝咖啡");
    assert!(b.recall("我喜欢 Rust", START + 7).is_empty());
    assert!(b.recall("咖啡店密码", START + 7).is_empty());
}

#[test]
fn another_writer_invalidates_a_snapshot_and_failed_edits_are_atomic() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::test(dir.path());
    let other = Store::test(dir.path());
    let first = store.apply(0, Change::Enable(true), START).unwrap();
    let b = store
        .apply(first.revision, learn("我没喝咖啡，我不喝咖啡"), START)
        .unwrap();
    assert!(b.facts.is_empty());
    let b = store.apply(b.revision, learn("我不喝咖啡"), START).unwrap();
    assert!(
        other
            .apply(
                b.revision,
                Change::Edit("咖啡".into(), "敏感密码".into()),
                START
            )
            .is_err()
    );
    assert!(store.current(b.revision));
    let after = other.apply(b.revision, Change::Clear, START).unwrap();
    assert!(!store.current(b.revision));
    assert!(store.apply(b.revision, learn("我不喝咖啡"), START).is_err());
    assert!(
        store
            .apply(after.revision, Change::Read, START)
            .unwrap()
            .facts
            .is_empty()
    );
}

#[test]
fn damaged_storage_is_not_replaced_on_read() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("memory.sqlite3");
    fs::write(&file, b"not a database").unwrap();
    let store = Store::test(dir.path());
    assert!(store.apply(0, Change::Read, START).is_err());
    assert!(!store.current(0));
    assert_eq!(fs::read(file).unwrap(), b"not a database");
}
