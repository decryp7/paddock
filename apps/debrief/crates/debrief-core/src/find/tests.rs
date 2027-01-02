use super::*;
use crate::limits::{FieldPath, Selection, KEPT_FIELDS};
use crate::workspace::{Workspace, WorkspaceStore};
use crate::Profile;
use paddock_limits::{Bounded, Cut};

/// A workspace over one invented CLEF log `host-agent.log` in a fresh folder.
fn store_with(name: &str, events: &[(&str, &str)]) -> WorkspaceStore {
    let dir = crate::test_dirs::scratch_dir(&format!("find-{name}"));
    let mut text = String::new();
    for (i, (msg, process)) in events.iter().enumerate() {
        text.push_str(&format!(
            "{{\"@t\":\"2026-10-14T09:{:02}:00.000Z\",\"@m\":\"{msg}\",\"ProcessName\":\"{process}\"}}\n",
            i % 60
        ));
    }
    std::fs::write(dir.join("host-agent.log"), text).unwrap();
    let mut ws = Workspace::new(Profile::default_profile()).unwrap();
    ws.open(std::slice::from_ref(&dir)).unwrap();
    WorkspaceStore::new(ws)
}

fn sample(name: &str) -> WorkspaceStore {
    store_with(
        name,
        &[
            ("Started CompanyA.Graphic.Builder.exe pid 4242", "agent.exe"),
            ("Render queue drained", "CompanyA.Graphic.Builder.exe"),
            ("Render queue drained", "CompanyA.Graphic.Builder.exe"),
            ("Loaded GraphicBuilder plugin", "agent.exe"),
            ("Unrelated heartbeat", "agent.exe"),
            ("graphic_builder cache warmed", "agent.exe"),
        ],
    )
}

/// The values that the words mean, without a book of names.
fn values_of(s: &(impl SearchSource + ?Sized), text: &str, limit: usize) -> Vec<ValueMatch> {
    resolve_names(s, text, limit, None).unwrap().values.into_parts().0
}

#[test]
fn a_phrase_finds_the_name_in_every_spelling() {
    let r = find(&sample("phrase"), "graphic builder", 0, 0).unwrap();
    assert_eq!(r.step, Some(FindStep::Phrase));
    assert_eq!(r.total, 3, "dotted, camelCase and underscored spellings: {r:#?}");
    assert_eq!(r.mention.as_deref(), Some("CompanyA.Graphic.Builder.exe"));
    assert!(r.hits.iter().all(|h| h.matched_in.contains(&"message".to_string())));
    assert!(
        r.note
            .contains("Also in field values: ProcessName = CompanyA.Graphic.Builder.exe (2 events)"),
        "{}",
        r.note
    );
    assert!(r.note.contains("3 events contain 'graphic builder'") && r.note.contains("mentioning CompanyA.Graphic.Builder.exe"));
}

#[test]
fn words_in_any_order_when_the_phrase_misses() {
    let r = find(&sample("order"), "builder graphic", 0, 0).unwrap();
    assert_eq!(r.step, Some(FindStep::Words));
    assert!(
        r.total >= 3 && r.note.starts_with("No exact match for 'builder graphic'"),
        "{}",
        r.note
    );
}

#[test]
fn parts_of_longer_words_when_words_miss() {
    let r = find(&sample("partial"), "raphic uilder", 0, 0).unwrap();
    assert_eq!(r.step, Some(FindStep::Partial), "{r:#?}");
    assert!(r.total >= 3 && r.note.contains("part of longer words"));
}

#[test]
fn field_values_are_found_and_say_where() {
    let s = store_with(
        "field",
        &[("Render queue drained", "CompanyA.Graphic.Builder.exe"), ("Idle", "agent.exe")],
    );
    let r = find(&s, "graphic builder", 0, 0).unwrap();
    assert_eq!(r.total, 1);
    assert_eq!(r.values.parts().0[0].field, "ProcessName");
    assert_eq!(r.values.parts().0[0].value, "CompanyA.Graphic.Builder.exe");
    assert_eq!((r.values.parts().0[0].via, r.values.parts().0[0].count), (Via::Parts, 1));
    assert_eq!(r.step, Some(FindStep::Value), "the name is only in a field: {r:#?}");
    assert!(
        r.hits[0].matched_in.iter().any(|m| m == "field:ProcessName"),
        "{:?}",
        r.hits[0].matched_in
    );
    assert_eq!(r.mention.as_deref(), Some("CompanyA.Graphic.Builder.exe"));
}

#[test]
fn a_value_only_in_a_field_is_found_by_the_last_step() {
    let s = store_with(
        "valueonly",
        &[("Render queue drained", "CompanyA.Graphic.Builder.exe"), ("Idle", "agent.exe")],
    );
    // The text is not in any message: the value is the only place.
    let r = find(&s, "graphic builder exe", 0, 0).unwrap();
    assert!(!r.note.contains("mentioning"), "{}", r.note);
    assert_eq!(r.step, Some(FindStep::Value), "{r:#?}");
    assert_eq!(r.total, 1);
    assert!(r.note.contains("ProcessName = CompanyA.Graphic.Builder.exe"), "{}", r.note);
}

#[test]
fn typos_resolve_to_values_and_nothing_found_suggests_them() {
    let s = store_with(
        "fuzzy",
        &[("Render queue drained", "CompanyA.Graphic.Builder.exe"), ("Idle", "agent.exe")],
    );
    let v = values_of(&s, "grafic bilder", 5);
    assert_eq!(
        (v.len(), v[0].via, v[0].value.as_str()),
        (1, Via::Fuzzy, "CompanyA.Graphic.Builder.exe")
    );
    let r = find(&s, "grafic bilder", 0, 0).unwrap();
    assert_eq!((r.step, r.total), (None, 0));
    assert!(
        r.note.contains("Did you mean CompanyA.Graphic.Builder.exe (ProcessName)?"),
        "{}",
        r.note
    );
    let none = find(&s, "zzzzqqq", 0, 0).unwrap();
    assert!(none.note.contains("not even partly") && none.values.parts().0.is_empty());
}

#[test]
fn exact_and_prefix_values_rank_before_fuzzy_and_by_count() {
    let s = store_with(
        "rank",
        &[
            ("a", "graphic.builder"),
            ("b", "graphic.builder"),
            ("c", "GraphicBuilder"),
            ("d", "graphic.builders.old"),
            ("e", "other"),
        ],
    );
    let v = values_of(&s, "graphic builder", 10);
    let ways: Vec<(&str, Via)> = v.iter().map(|m| (m.value.as_str(), m.via)).collect();
    assert_eq!(ways[0], ("graphic.builder", Via::Exact), "{ways:?}");
    assert!(v.iter().all(|m| m.via != Via::Fuzzy));
    assert!(values_of(&s, "--", 5).is_empty());
}

#[test]
fn replies_are_bounded_and_paged() {
    let many: Vec<(String, &str)> = (0..70).map(|i| (format!("graphic builder step {i}"), "agent.exe")).collect();
    let refs: Vec<(&str, &str)> = many.iter().map(|(m, p)| (m.as_str(), *p)).collect();
    let s = store_with("paged", &refs);
    let r = find(&s, "graphic builder", 0, 1000).unwrap();
    assert_eq!((r.total, r.hits.len()), (70, MAX_LIMIT));
    let page2 = find(&s, "graphic builder", 50, 1000).unwrap();
    assert_eq!(page2.hits.len(), 20);
    assert_eq!(find(&s, "graphic builder", 0, 0).unwrap().hits.len(), DEFAULT_LIMIT);
    let long = "word ".repeat(200);
    assert!(find(&s, &long, 0, 0).unwrap().text.chars().count() <= MAX_TEXT_CHARS);
    let empty = find(&s, " -- ", 0, 0).unwrap();
    assert_eq!((empty.step, empty.hits.len()), (None, 0));
    assert!(empty.note.contains("no words"));
}

#[test]
fn a_quoted_text_is_one_phrase() {
    let r = find(&sample("quoted"), "\"graphic builder\"", 0, 0).unwrap();
    assert_eq!((r.step, r.total), (Some(FindStep::Phrase), 3));
}

#[test]
fn a_source_name_is_a_value() {
    let s = store_with("source", &[("hello", "agent.exe")]);
    let v = values_of(&s, "host agent", 5);
    let src = v.iter().find(|m| m.field == SOURCE_FIELD).expect("source matched");
    assert!(src.source.is_some() && src.via != Via::Fuzzy);
    let r = find(&s, "host agent log", 0, 0).unwrap();
    assert!(r.step.is_some(), "{r:#?}");
}

#[test]
fn hits_say_exception_and_template_and_empty_values_never_match() {
    let dir = crate::test_dirs::scratch_dir("find-exc");
    let line = "{\"@t\":\"2026-10-14T09:00:00.000Z\",\"@mt\":\"Crash in {Name}\",\"Name\":\"x\",\"@m\":\"Crash in x\",\"@x\":\"System.InvalidOperationException: Graphic.Builder died\"}\n";
    std::fs::write(dir.join("a.log"), line).unwrap();
    let mut ws = Workspace::new(Profile::default_profile()).unwrap();
    ws.open(std::slice::from_ref(&dir)).unwrap();
    let s = WorkspaceStore::new(ws);
    let r = find(&s, "graphic builder", 0, 0).unwrap();
    assert_eq!(r.hits[0].matched_in, ["exception"], "{r:#?}");
    let r = find(&s, "crash name", 0, 0).unwrap();
    assert!(r.hits[0].matched_in.contains(&"template".to_string()), "{r:#?}");
    let w = WordQuery::parse("a");
    assert_eq!(via("a", &w, &trigrams("a"), "--"), None);
    assert_eq!(mention("no match here", &["zzz".to_string()]), None);
    assert_eq!(mention("x", &[]), None);
}

#[test]
fn a_name_only_in_message_text_is_resolved_with_its_kind() {
    let s = store_with("entity", &[("Started Acme.Render.Worker.exe", "agent"), ("idle", "agent")]);
    for text in ["render worker", "rendr wrker", "RenderWorker"] {
        let v = values_of(&s, text, 5);
        let m = v
            .iter()
            .find(|m| m.value == "Acme.Render.Worker.exe")
            .unwrap_or_else(|| panic!("{text}: {v:#?}"));
        assert_eq!(
            (m.field.as_str(), m.kind),
            (ENTITY_FIELD, Some(crate::entities::EntityKind::Executable)),
            "{text}"
        );
        assert_eq!(m.seen_in, ["host-agent.log"]);
    }
    // The Value step finds the events of an entity by its text.
    let r = find(&s, "rendr wrker", 0, 5).unwrap();
    assert!(r.note.contains("Did you mean Acme.Render.Worker.exe (executable)"), "{}", r.note);
    let m = &values_of(&s, "render worker", 1)[0];
    assert_eq!(
        (m.label().as_str(), m.describe().as_str()),
        ("executable", "executable Acme.Render.Worker.exe")
    );
}

/// A store whose catalogue is not built yet: everything else is the workspace's.
struct Unbuilt(WorkspaceStore, u64);

impl SearchSource for Unbuilt {
    fn summary(&self) -> StoreResult<crate::ports::SummaryReply> {
        SearchSource::summary(&self.0)
    }
    fn read(&self, req: &ReadQuery) -> StoreResult<crate::ports::ReadReply> {
        SearchSource::read(&self.0, req)
    }
    fn facet(&self, req: &FacetRequest) -> StoreResult<crate::api::Facet> {
        SearchSource::facet(&self.0, req)
    }
    fn exception_groups(&self) -> StoreResult<Bounded<Vec<crate::exceptions::ExceptionGroup>>> {
        SearchSource::exception_groups(&self.0)
    }
    fn catalogue(&self, _: &CatalogueRequest) -> StoreResult<crate::catalogue::CatalogueReply> {
        Ok(crate::catalogue::CatalogueReply {
            built: false,
            pending: self.1,
            candidates: Bounded::complete(Vec::new()),
        })
    }
}

/// Names that were counted away before looked as if there were no others.
#[test]
fn a_list_of_values_that_is_cut_says_how_many_there_are() {
    let many: Vec<(String, String)> = (0..13).map(|i| ("tick".into(), format!("render.worker{i:02}.exe"))).collect();
    let many: Vec<(&str, &str)> = many.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
    let s = store_with("values-cut", &many);
    let said = |limit: usize| {
        let values = resolve_names(&s, "render", limit, None).unwrap().values;
        let cuts: Vec<String> = values.cuts().iter().map(Cut::describe).collect();
        (values.parts().0.len(), cuts)
    };
    let of = |shown: usize| format!("values: showing the first {shown} of 13 (find.values)");
    assert_eq!(said(100), (12, vec![of(12)]));
    assert_eq!(said(5), (5, vec![of(5)]));
    let s = store_with("values-whole", &many[..12]);
    assert!(resolve_names(&s, "render", 100, None).unwrap().values.is_complete());
    let found = find(&s, "render", 0, 0).unwrap();
    assert_eq!(found.values.parts().0.len(), 12);
}

/// 2597: names beyond the ones that are compared are not in the number of matches.
#[test]
fn planted_total_exact() {
    a_number_of_values_is_not_exact_when_not_all_names_were_compared();
}

#[test]
fn a_number_of_values_is_not_exact_when_not_all_names_were_compared() {
    let many: Vec<String> = (0..2_100).map(|i| format!("Started srv{i:04}.worker.exe")).collect();
    let many: Vec<(&str, &str)> = many.iter().map(|m| (m.as_str(), "agent")).collect();
    let found = resolve_names(&store_with("values-alike", &many), "worker", 100, None).unwrap();
    let cuts: Vec<String> = found.values.cuts().iter().map(Cut::describe).collect();
    assert_eq!(cuts, ["values: showing the first 12 of more than 1,999 (find.values)"]);
    assert_eq!(found.not_searched, ["Only the 2000 names most like it were compared."]);
}

#[test]
fn planted_pending_only() {
    until_the_catalogue_is_built_values_come_from_facets();
}

#[test]
fn until_the_catalogue_is_built_values_come_from_facets() {
    let logs = || {
        store_with(
            "unbuilt",
            &[("Started Acme.Render.Worker.exe", "Acme.Render.Worker.exe"), ("idle", "agent")],
        )
    };
    let s = Unbuilt(logs(), 1);
    let v = values_of(&s, "render worker", 5);
    assert_eq!(v.len(), 1, "{v:#?}");
    assert_eq!(
        (v[0].field.as_str(), v[0].kind),
        ("ProcessName", None),
        "the names in message text need the catalogue"
    );
    // 2603: nothing is pending any more while the names of the last log are being saved, and they can't be searched yet.
    for pending in [1, 0] {
        let said = resolve_names(&Unbuilt(logs(), pending), "zebrafish", 5, None).unwrap();
        assert!(said.values.parts().0.is_empty());
        assert_eq!(said.not_searched, ["The names in the texts of the logs were not searched."]);
    }
}

/// A store that still reads logs in and lists only some of their fields; nothing matches any text.
struct Reading(WorkspaceStore);

impl SearchSource for Reading {
    fn summary(&self) -> StoreResult<crate::ports::SummaryReply> {
        let mut s = SearchSource::summary(&self.0)?;
        let first = Selection::First { from: 0 };
        s.fields = s.fields.and(Some(Cut::maybe(&KEPT_FIELDS, FieldPath::lit("fields"), 1, first)));
        Ok(s)
    }
    fn read(&self, _: &ReadQuery) -> StoreResult<crate::ports::ReadReply> {
        Ok(crate::ports::ReadReply {
            reading_in: true,
            ..crate::ports::ReadReply::whole(Vec::new())
        })
    }
    fn facet(&self, req: &FacetRequest) -> StoreResult<crate::api::Facet> {
        SearchSource::facet(&self.0, req)
    }
    fn exception_groups(&self) -> StoreResult<Bounded<Vec<crate::exceptions::ExceptionGroup>>> {
        SearchSource::exception_groups(&self.0)
    }
}

/// 2395: "no events contain it" is only said when everything was looked at.
#[test]
fn nothing_found_while_logs_are_read_in_says_what_was_not_searched() {
    let s = Reading(store_with(
        "reading",
        &[("Started Acme.Render.Worker.exe", "Acme.Render.Worker.exe")],
    ));
    let unseen = " Logs are still being read in. Your logs have more fields than the 1 that were searched.";
    let none = find(&s, "zebrafish", 0, 0).unwrap();
    assert_eq!(none.note, format!("Nothing that was searched matches 'zebrafish'.{unseen}"));
    assert_eq!(none.not_searched.len(), 2);
    let like = find(&s, "render worker", 0, 0).unwrap();
    assert!(
        like.note.starts_with("No event so far contains 'render worker'. Did you mean Acme"),
        "{}",
        like.note
    );
    assert!(like.note.ends_with(unseen), "{}", like.note);
}

/// A store whose catalogue still lists a name whose events are gone: nothing matches any text, the catalogue knows the name.
struct Stale(WorkspaceStore, Scope);

impl SearchSource for Stale {
    fn summary(&self) -> StoreResult<crate::ports::SummaryReply> {
        SearchSource::summary(&self.0)
    }
    fn read(&self, req: &ReadQuery) -> StoreResult<crate::ports::ReadReply> {
        let mut p = SearchSource::read(&self.0, req)?;
        let q = &req.page.query;
        if !(q.text.is_empty() && q.filters.is_empty() && q.sources.is_empty() && q.ql.is_empty()) {
            p = crate::ports::ReadReply::whole(Vec::new());
        }
        Ok(p)
    }
    fn facet(&self, req: &FacetRequest) -> StoreResult<crate::api::Facet> {
        SearchSource::facet(&self.0, req)
    }
    fn exception_groups(&self) -> StoreResult<Bounded<Vec<crate::exceptions::ExceptionGroup>>> {
        SearchSource::exception_groups(&self.0)
    }
    fn catalogue(&self, _: &CatalogueRequest) -> StoreResult<crate::catalogue::CatalogueReply> {
        Ok(crate::catalogue::CatalogueReply {
            built: true,
            pending: 0,
            candidates: Bounded::complete(vec![crate::catalogue::Candidate {
                scope: self.1.clone(),
                name: "Gone.Worker.exe".into(),
                count: 3,
                first_ts: None,
                last_ts: None,
                seen_in: Vec::new(),
            }]),
        })
    }
}

#[test]
fn a_name_the_catalogue_remembers_is_searched_by_its_text_when_the_words_find_nothing() {
    let store = store_with("stale", &[("idle", "agent")]);
    // The Value step finds nothing here either (the stub has no events): the reply suggests the name.
    let r = find(
        &Stale(store, Scope::Entity(crate::entities::EntityKind::Executable)),
        "Gone.Worker.exe",
        0,
        5,
    )
    .unwrap();
    assert_eq!(r.step, None);
    assert!(r.note.contains("Did you mean Gone.Worker.exe (executable)"), "{}", r.note);
    assert_eq!(r.values.parts().0[0].value, "Gone.Worker.exe");
}

// Human-like names -------------------------------------------------------------------------------------------------

mod names {
    use super::*;
    use crate::names::alias_job::{AliasJobConfig, AliasModel};
    use crate::names::Names;

    fn spelled() -> WorkspaceStore {
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let unique = format!("names-{}", N.fetch_add(1, std::sync::atomic::Ordering::SeqCst));
        store_with(
            &unique,
            &[
                ("Started CompanyA.Graphic.Builder.exe pid 4242", "agent.exe"),
                ("Render queue drained by graphicbuilder.exe", "agent.exe"),
                ("Loaded GraphicBuilder.exe plugin", "agent.exe"),
                ("Loaded graphicbuilder.exe again", "agent.exe"),
                ("Started CompanyA.Tray.Agent.exe", "agent.exe"),
                ("Started CompanyA.Report.Builder.exe", "agent.exe"),
            ],
        )
    }

    fn resolve(store: &WorkspaceStore, names: &Names, text: &str) -> Resolved {
        let ctx = names.context().clone();
        let settings = names.settings();
        names
            .read(|book, vocab| {
                resolve_names(
                    store,
                    text,
                    5,
                    Some(&NameLayer {
                        book,
                        vocab,
                        ctx: &ctx,
                        settings,
                    }),
                )
            })
            .unwrap()
    }

    struct Model;
    impl AliasModel for Model {
        fn version(&self) -> String {
            "fake-1".into()
        }
        fn complete(&self, prompt: &str) -> Result<String, String> {
            // The fake model answers for whatever group is item 1..n in the prompt, by the name it sees.
            let mut items = Vec::new();
            for (i, line) in prompt.lines().filter(|l| l.contains(". [")).enumerate() {
                let aliases = if line.to_lowercase().contains("graphicbuilder") {
                    "[\"image editor\"]"
                } else {
                    "[]"
                };
                items.push(format!("{{\"id\":{},\"name\":\"Thing {}\",\"aliases\":{aliases}}}", i + 1, i));
            }
            Ok(format!("{{\"items\":[{}]}}", items.join(",")))
        }
    }

    #[test]
    fn layer_one_joins_spellings_and_says_why() {
        let s = spelled();
        let names = Names::default();
        assert!(names.refresh(&s).unwrap() >= 3);
        for q in ["graphic builder", "graphicbuilder", "Graphic-Builder.exe"] {
            let r = resolve(&s, &names, q);
            let top = &r.values.parts().0[0];
            assert_eq!(top.group.as_deref(), Some("executable|graphic builder"), "{q}: {r:#?}");
            assert_eq!(top.spellings.len(), 2, "the catalogue folds case: {q}");
            assert_eq!(top.count, 4);
            assert!(!top.why.is_empty() && !top.evidence.is_empty(), "{q}: {top:#?}");
            assert!(r.clarify.is_none());
        }
        let typo = resolve(&s, &names, "grafic bilder");
        assert_eq!(typo.values.parts().0[0].via, Via::Fuzzy);
        assert!(typo.values.parts().0[0].why.contains("close spelling"));
    }

    #[test]
    fn layer_two_alias_resolves_synonyms_and_is_off_without_a_model() {
        let s = spelled();
        let names = Names::default();
        names.refresh(&s).unwrap();
        let cfg = AliasJobConfig {
            min_count: 1,
            pause: std::time::Duration::ZERO,
            ..AliasJobConfig::default()
        };
        assert!(resolve(&s, &names, "image editor").values.parts().0.is_empty());
        assert_eq!(names.run_alias_job(None, &cfg, &|| false).skipped, "no model");
        assert!(resolve(&s, &names, "image editor").values.parts().0.is_empty());
        assert!(names.run_alias_job(Some(&Model), &cfg, &|| false).stored >= 1);
        let r = resolve(&s, &names, "image editor");
        assert_eq!(r.values.parts().0[0].via, Via::Alias);
        assert_eq!(r.values.parts().0[0].group.as_deref(), Some("executable|graphic builder"));
        assert!(r.values.parts().0[0].why.starts_with("AI alias"));
        // Settings: AI aliases off.
        names.set_settings(crate::names::NameSettings {
            ai_aliases: false,
            context: true,
        });
        assert!(resolve(&s, &names, "image editor").values.parts().0.is_empty());
    }

    #[test]
    fn a_tie_is_a_question_and_the_inspector_breaks_it() {
        let s = spelled();
        let names = Names::default();
        names.refresh(&s).unwrap();
        let ctx = names.context().clone();
        let layer_find = |names: &Names, ctx: &SearchContext| {
            names.read(|book, vocab| {
                find_with(
                    &s,
                    "builder",
                    0,
                    5,
                    Some(&NameLayer {
                        book,
                        vocab,
                        ctx,
                        settings: names.settings(),
                    }),
                )
                .unwrap()
            })
        };
        let r = layer_find(&names, &ctx);
        let q = r.clarify.as_ref().expect("two builders tie");
        assert!(
            q.question.contains("Graphic Builder (process) or Report Builder (process)"),
            "{}",
            q.question
        );
        assert!(r.note.contains(&q.question));
        names.context().inspected = Some("Started CompanyA.Report.Builder.exe".into());
        let ctx = names.context().clone();
        let r = layer_find(&names, &ctx);
        assert!(r.clarify.is_none());
        assert_eq!(r.values.parts().0[0].group.as_deref(), Some("executable|report builder"));
        assert!(r.values.parts().0[0].why.contains("inspecting"));
        assert!(r.note.contains("because:") && r.note.contains("Example events"), "{}", r.note);
    }

    #[test]
    fn accepting_a_match_teaches_it_and_outranks_the_model() {
        let s = spelled();
        let names = Names::default();
        names.refresh(&s).unwrap();
        let cfg = AliasJobConfig {
            min_count: 1,
            pause: std::time::Duration::ZERO,
            ..AliasJobConfig::default()
        };
        names.run_alias_job(Some(&Model), &cfg, &|| false);
        names.write(|b| b.accept("image editor", "executable|tray agent", false));
        let r = resolve(&s, &names, "image editor");
        assert_eq!(r.values.parts().0[0].group.as_deref(), Some("executable|tray agent"));
        assert_eq!(r.values.parts().0[0].via, Via::UserAlias);
        assert!(r.clarify.is_none());
        names.write(|b| b.undo());
        assert_eq!(resolve(&s, &names, "image editor").values.parts().0[0].via, Via::Alias);
    }

    #[test]
    fn anchors_break_a_tie_by_the_names_seen_around_each_candidate() {
        let s = store_with(
            "names-anchored",
            &[
                ("Started CompanyA.Graphic.Builder.exe pid 4242", "agent.exe"),
                ("Loaded graphicbuilder.exe plugin", "agent.exe"),
                ("CompanyA.Tray.Agent.exe launched CompanyA.Report.Builder.exe", "agent.exe"),
                ("CompanyA.Tray.Agent.exe asked CompanyA.Report.Builder.exe to run", "agent.exe"),
                ("Started CompanyA.Tray.Agent.exe", "agent.exe"),
            ],
        );
        let names = Names::default();
        names.refresh(&s).unwrap();
        let tied = resolve(&s, &names, "builder");
        assert!(tied.clarify.is_some(), "two builders tie without context");
        names.context().anchors = vec!["CompanyA.Tray.Agent.exe".into()];
        let r = resolve(&s, &names, "builder");
        assert!(r.clarify.is_none(), "{r:#?}");
        assert_eq!(r.values.parts().0[0].group.as_deref(), Some("executable|report builder"), "{r:#?}");
        // With the context switched off the anchors are not read.
        names.set_settings(crate::names::NameSettings {
            ai_aliases: true,
            context: false,
        });
        assert!(resolve(&s, &names, "builder").clarify.is_some());
    }

    #[test]
    fn every_way_of_matching_has_a_phrase_and_a_rank() {
        let ways = [
            Via::UserAlias,
            Via::Exact,
            Via::Segmented,
            Via::Parts,
            Via::Alias,
            Via::Prefix,
            Via::Abbreviation,
            Via::Fuzzy,
        ];
        for w in ways {
            assert!(!w.phrase().is_empty());
        }
        let ranks: Vec<f64> = ways.iter().map(|w| w.base()).collect();
        assert!(ranks.windows(2).all(|p| p[0] > p[1]), "{ranks:?}");
        let hows = [
            (How::UserAlias, Via::UserAlias),
            (How::Exact, Via::Exact),
            (How::Segmented, Via::Segmented),
            (How::Parts, Via::Parts),
            (How::Prefix, Via::Prefix),
            (How::Alias, Via::Alias),
            (How::Abbreviation, Via::Abbreviation),
            (How::Typo, Via::Fuzzy),
        ];
        for (h, v) in hows {
            assert_eq!(Via::from_how(h), v);
        }
    }

    #[test]
    fn field_values_and_sources_are_matched_next_to_the_entities() {
        let s = spelled();
        let names = Names::default();
        names.refresh(&s).unwrap();
        let r = resolve(&s, &names, "agent");
        let groups: Vec<Option<&str>> = r.values.parts().0.iter().map(|v| v.group.as_deref()).collect();
        assert!(groups.contains(&Some("field:ProcessName|agent")), "{groups:?}");
        assert!(groups.contains(&Some("executable|tray agent")), "{groups:?}");
        let source = r
            .values
            .parts()
            .0
            .iter()
            .find(|v| v.value == "host-agent.log")
            .expect("the source is a plain match");
        assert!(source.group.is_none() && source.source.is_some(), "{source:#?}");
        let ctx = names.context().clone();
        let found = names.read(|book, vocab| {
            let settings = names.settings();
            let layer = NameLayer {
                book,
                vocab,
                ctx: &ctx,
                settings,
            };
            find_with(&s, "agent", 0, 5, Some(&layer)).unwrap()
        });
        assert_eq!(found.step, Some(FindStep::Words));
        assert!(
            found.note.contains("Also in field values: ProcessName = agent.exe"),
            "{}",
            found.note
        );
        // A name written one way only has no "also written as".
        let tray = names.read(|book, vocab| {
            let layer = NameLayer {
                book,
                vocab,
                ctx: &ctx,
                settings: names.settings(),
            };
            find_with(&s, "tray agent", 0, 5, Some(&layer)).unwrap()
        });
        assert!(tray.total >= 1 && !tray.note.contains("Also written as"), "{}", tray.note);
    }

    #[test]
    fn a_fuzzy_name_is_offered_without_its_spellings_or_evidence() {
        let s = spelled();
        let names = Names::default();
        names.refresh(&s).unwrap();
        let ctx = names.context().clone();
        let found = names.read(|book, vocab| {
            let settings = names.settings();
            let layer = NameLayer {
                book,
                vocab,
                ctx: &ctx,
                settings,
            };
            find_with(&s, "bilder", 0, 5, Some(&layer)).unwrap()
        });
        assert_eq!(found.step, None);
        assert!(
            found
                .note
                .starts_with("No events contain 'bilder'. Did you mean graphicbuilder.exe"),
            "{}",
            found.note
        );
        assert!(
            !found.note.contains("Also written as") && !found.note.contains("Example events"),
            "{}",
            found.note
        );
        // A group with several spellings says how else it is written.
        let typo = names.read(|book, vocab| {
            let layer = NameLayer {
                book,
                vocab,
                ctx: &ctx,
                settings: names.settings(),
            };
            find_with(&s, "grafic bilder", 0, 5, Some(&layer)).unwrap()
        });
        assert!(
            typo.note.contains("Did you mean") && typo.note.contains("Also written as"),
            "{}",
            typo.note
        );
    }

    #[test]
    fn without_a_book_nothing_changes() {
        let s = spelled();
        let plain = values_of(&s, "graphic builder", 5);
        let with = resolve_names(&s, "graphic builder", 5, None).unwrap();
        assert_eq!(plain, with.values.into_parts().0);
        assert!(plain.iter().all(|v| v.group.is_none() && v.spellings.is_empty()));
    }
}
