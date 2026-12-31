use super::declared::{Kind, Scope};
use super::sccache::*;
use super::*;
use paddock_env::MapVars;

/// A child that must get no credential is told them by name (`paddock_env::secret_names`), so every declared secret has a telling name.
#[test]
fn every_declared_secret_is_a_secret_by_its_name() {
    let secrets: Vec<&str> = DECLARED
        .iter()
        .filter(|d| d.kind.is_secret())
        .map(|d| d.name)
        .collect();
    assert!(secrets.len() > 5, "found only {secrets:?}");
    let missed: Vec<&&str> = secrets
        .iter()
        .filter(|n| !paddock_env::secret_names::is_secret_name(n))
        .collect();
    assert!(missed.is_empty(), "not told by name: {missed:?}");
}

#[test]
fn the_table_is_sorted_named_and_consistent() {
    let names: Vec<&str> = DECLARED.iter().map(|d| d.name).collect();
    let mut sorted = names.clone();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(
        names, sorted,
        "DECLARED is sorted by name with no repeat (declaration() searches it)"
    );
    for d in DECLARED {
        assert!(d.name.starts_with("PADDOCK_"), "{}", d.name);
        assert!(
            !d.what.is_empty() && d.what.ends_with(['.', ')']),
            "{} needs one sentence",
            d.name
        );
        assert_eq!(
            d.kind.is_secret(),
            d.scope == Scope::Secret,
            "{}: a secret kind and a secret scope go together",
            d.name
        );
        assert!(
            !(d.kind.is_secret() && d.default.is_some()),
            "{}: a secret has no default",
            d.name
        );
        if d.kind == Kind::Number {
            assert!(
                d.default
                    .is_none_or(|v| v.bytes().all(|b| b.is_ascii_digit())),
                "{}",
                d.name
            );
        }
    }
    assert_eq!(
        declaration("PADDOCK_DISK_REFUSE_GIB").map(|d| d.default),
        Some(Some("50"))
    );
    assert!(declaration("PADDOCK_NOT_A_THING").is_none());
}

#[test]
fn a_number_is_a_u64_and_a_bad_one_falls_back_to_the_default() {
    let d = declaration("PADDOCK_DISK_REFUSE_GIB").unwrap();
    let get = |v: &str| Settings::new(&MapVars::new().with(d.name, v)).number_or_default(d);
    assert_eq!(get("45"), Some(45));
    assert_eq!(get(" 45 "), Some(45), "trimmed");
    assert_eq!(get("4x"), Some(50), "not digits: the default");
    assert_eq!(get(""), Some(50));
    assert_eq!(Settings::new(&MapVars::new()).number(d), None);
}

#[test]
fn a_switch_is_on_unless_empty_zero_or_false_and_an_exact_one_only_for_its_value() {
    let sw = declaration("PADDOCK_AUDIT_ENFORCE").unwrap();
    let on = |d: &Decl, v: &str| Settings::new(&MapVars::new().with(d.name, v)).is_on(d);
    assert!(on(sw, "1") && on(sw, "yes"));
    assert!(!on(sw, "0") && !on(sw, "false") && !on(sw, ""));
    assert!(!Settings::new(&MapVars::new()).is_on(sw));
    let ex = declaration("PADDOCK_TAG_REHEARSAL").unwrap();
    assert!(
        on(ex, "1") && !on(ex, "yes") && !on(ex, "true"),
        "Exact(\"1\") reads only 1"
    );
    let ssl = declaration("PADDOCK_SCCACHE_S3_SSL").unwrap();
    assert!(on(ssl, "true") && !on(ssl, "1"));
}

#[test]
fn a_secret_never_prints_and_a_bad_one_is_refused_without_its_value() {
    let d = declaration("PADDOCK_TEST_CACHE_SECRET").unwrap();
    let ok = Settings::new(&MapVars::new().with(d.name, " hunter2-secret "))
        .secret(d)
        .unwrap()
        .unwrap();
    assert_eq!(ok.expose(), "hunter2-secret");
    assert!(!format!("{ok:?} {ok}").contains("hunter2"));
    assert_eq!(Settings::new(&MapVars::new()).secret(d), Ok(None));
    assert_eq!(
        Settings::new(&MapVars::new().with(d.name, "  ")).secret(d),
        Ok(None)
    );
    let e = Settings::new(&MapVars::new().with(d.name, "two\nlines-hunter2"))
        .secret(d)
        .unwrap_err();
    assert!(e.0.contains(d.name) && !e.0.contains("hunter2"), "{e}");
}

#[test]
fn layered_environments_read_the_first_that_holds_the_name() {
    let (a, b) = (
        MapVars::new().with("A", "1"),
        MapVars::new().with("A", "2").with("B", "3"),
    );
    let l = Layered(&[&a, &b]);
    assert_eq!(
        (l.get("A"), l.get("B"), l.get("C")),
        (Some("1".into()), Some("3".into()), None)
    );
    let map = HashMap::from([("K".to_string(), "v".to_string())]);
    assert_eq!(EnvMap(&map).get("K"), Some("v".into()));
}

#[test]
fn the_endpoint_is_read_once_and_says_what_the_variable_should_hold() {
    assert_eq!(parse_endpoint("http://h:1"), Ok((false, "h:1".into())));
    assert_eq!(parse_endpoint("https://h:1/"), Ok((true, "h:1".into())));
    assert_eq!(
        parse_endpoint("h:1"),
        Ok((false, "h:1".into())),
        "a bare host:port is plain HTTP"
    );
    let at = parse_endpoint("http://user:pw@h:1").unwrap_err();
    assert!(at.contains('@') && !at.contains("pw"), "{at}");
    for bad in ["http://h:1/path", "h", "http://http://h:1"] {
        assert!(
            parse_endpoint(bad)
                .unwrap_err()
                .contains("http://host:port"),
            "{bad}"
        );
    }
}

fn ci_vars(extra: &[(&str, &str)]) -> MapVars {
    let mut v = MapVars::new()
        .with("PADDOCK_SCCACHE_S3_ACCESS_KEY_ID", "test-id")
        .with("PADDOCK_SCCACHE_S3_SECRET_ACCESS_KEY", "test-secret")
        .with("PADDOCK_SCCACHE_S3_BUCKET", "bkt")
        .with("PADDOCK_SCCACHE_S3_ENDPOINT", "http://s3.test:9000");
    for (k, x) in extra {
        v = v.with(k, *x);
    }
    v
}

#[test]
fn the_ci_level_is_built_from_the_variables_and_its_key_never_prints() {
    let s3 = S3Ci::from_vars(&ci_vars(&[]), "Linux", "aarch64").unwrap();
    assert_eq!(
        (s3.bucket.as_str(), s3.endpoint.as_str(), s3.ssl),
        ("bkt", "s3.test:9000", false)
    );
    assert_eq!(s3.prefix, "paddock-ci/Linux-aarch64");
    assert_eq!(
        (s3.key.0.expose(), s3.key.1.expose()),
        ("test-id", "test-secret")
    );
    assert!(!format!("{s3:?}").contains("test-secret") && !format!("{s3:?}").contains("test-id"));
}

#[test]
fn a_release_a_tag_or_a_rehearsal_never_reads_the_shared_store() {
    for (k, v) in [
        ("GITHUB_REF", "refs/tags/v1"),
        ("PADDOCK_TAG_REHEARSAL", "1"),
        ("PADDOCK_DEV_DOWNLOAD", "0"),
        ("PADDOCK_DEV_DOWNLOAD", "unknown"),
    ] {
        let off = S3Ci::from_vars(&ci_vars(&[(k, v)]), "Linux", "x86_64").unwrap_err();
        assert!(
            !off.warn && off.why.contains("never reads the shared S3 cache"),
            "{k}: {off:?}"
        );
    }
    assert!(
        S3Ci::from_vars(
            &ci_vars(&[
                ("PADDOCK_DEV_DOWNLOAD", "local"),
                ("PADDOCK_TAG_REHEARSAL", "yes")
            ]),
            "Linux",
            "x86_64"
        )
        .is_ok()
    );
}

#[test]
fn a_missing_key_half_or_variable_says_which_and_how_loudly() {
    let none = S3Ci::from_vars(&MapVars::new(), "Linux", "x86_64").unwrap_err();
    assert!(!none.warn && none.why.contains("passes no S3 key"));
    let no_id = MapVars::new().with("PADDOCK_SCCACHE_S3_SECRET_ACCESS_KEY", "s");
    assert!(
        S3Ci::from_vars(&no_id, "Linux", "x86_64")
            .unwrap_err()
            .why
            .contains("PADDOCK_SCCACHE_S3_ACCESS_KEY_ID")
    );
    let no_secret = MapVars::new().with("PADDOCK_SCCACHE_S3_ACCESS_KEY_ID", "i");
    assert!(
        S3Ci::from_vars(&no_secret, "Linux", "x86_64")
            .unwrap_err()
            .why
            .contains("PADDOCK_SCCACHE_S3_SECRET_ACCESS_KEY")
    );
    let keys = MapVars::new()
        .with("PADDOCK_SCCACHE_S3_ACCESS_KEY_ID", "i")
        .with("PADDOCK_SCCACHE_S3_SECRET_ACCESS_KEY", "s");
    let off = S3Ci::from_vars(&keys, "Linux", "x86_64").unwrap_err();
    assert!(
        off.warn && off.why.contains("PADDOCK_SCCACHE_S3_BUCKET"),
        "{off:?}"
    );
    let bad = S3Ci::from_vars(
        &ci_vars(&[("PADDOCK_SCCACHE_S3_ENDPOINT", "http://u:p@h:1")]),
        "Linux",
        "x86_64",
    )
    .unwrap_err();
    assert!(bad.warn && !bad.why.contains(":p@"));
}

#[test]
fn the_store_endpoint_has_no_default_and_an_unset_one_says_where_to_set_it() {
    let e = |v: MapVars| s3_endpoint(&Settings::new(&v));
    let unset = e(MapVars::new()).unwrap_err();
    assert!(
        unset.contains("PADDOCK_SCCACHE_S3_ENDPOINT is not set")
            && unset.contains("sccache-s3.env"),
        "{unset}"
    );
    assert!(
        super::declared::PADDOCK_SCCACHE_S3_ENDPOINT
            .default
            .is_none(),
        "a default would be a machine's address in code (ER-62)"
    );
    assert_eq!(
        e(MapVars::new().with("PADDOCK_SCCACHE_S3_ENDPOINT", "https://x:2")),
        Ok((true, "x:2".into()))
    );
    assert!(e(MapVars::new().with("PADDOCK_SCCACHE_S3_ENDPOINT", "x:2/p")).is_err());
}

#[test]
fn the_test_cache_address_takes_the_scheme_from_the_endpoint_and_never_adds_it_twice() {
    let a = |v: MapVars| test_cache_address(&Settings::new(&v));
    assert_eq!(
        a(MapVars::new().with("PADDOCK_SCCACHE_S3_ENDPOINT", "192.0.2.10:15000")).unwrap(),
        TestCacheAddress {
            base: "http://192.0.2.10:15000".into(),
            region: "auto".into()
        }
    );
    let tls = a(MapVars::new()
        .with("PADDOCK_SCCACHE_S3_ENDPOINT", "https://h:1")
        .with("PADDOCK_SCCACHE_S3_REGION", "eu"))
    .unwrap();
    assert_eq!(
        (tls.base.as_str(), tls.region.as_str()),
        ("https://h:1", "eu")
    );
    let ssl = a(MapVars::new()
        .with("PADDOCK_SCCACHE_S3_ENDPOINT", "h:1")
        .with("PADDOCK_SCCACHE_S3_SSL", "true"))
    .unwrap();
    assert_eq!(
        ssl.base, "https://h:1",
        "the SSL variable turns TLS on for a bare host:port"
    );
    assert!(a(MapVars::new().with("PADDOCK_SCCACHE_S3_ENDPOINT", "http://http://h:1")).is_err());
}

#[test]
fn the_test_cache_key_needs_both_halves() {
    let k = |v: MapVars| test_cache_key(&Settings::new(&v));
    assert_eq!(k(MapVars::new()), Ok(None));
    assert_eq!(
        k(MapVars::new().with("PADDOCK_TEST_CACHE_KEY_ID", "i")),
        Ok(None),
        "one half is no key: the reader falls back"
    );
    let both = k(MapVars::new()
        .with("PADDOCK_TEST_CACHE_KEY_ID", "i")
        .with("PADDOCK_TEST_CACHE_SECRET", "s"))
    .unwrap()
    .unwrap();
    assert_eq!((both.0.expose(), both.1.expose()), ("i", "s"));
}

#[test]
fn the_server_settings_carry_the_chain_the_bucket_the_endpoint_tls_and_the_prefix() {
    let v: HashMap<_, _> = multilevel_settings("/d", "1G", "b", "h:1", true, "p/x")
        .into_iter()
        .collect();
    assert_eq!(v["SCCACHE_MULTILEVEL_CHAIN"], "disk,s3");
    assert_eq!(v["SCCACHE_MULTILEVEL_WRITE_ERROR_POLICY"], "l0");
    assert_eq!(
        (
            v["SCCACHE_BUCKET"].as_str(),
            v["SCCACHE_ENDPOINT"].as_str(),
            v["SCCACHE_S3_USE_SSL"].as_str()
        ),
        ("b", "h:1", "true")
    );
    assert_eq!(
        (
            v["SCCACHE_S3_KEY_PREFIX"].as_str(),
            v["SCCACHE_DIR"].as_str(),
            v["SCCACHE_CACHE_SIZE"].as_str()
        ),
        ("p/x", "/d", "1G")
    );
    assert_eq!(
        multilevel_settings("/d", "1G", "b", "h:1", false, "p")
            .iter()
            .find(|(k, _)| k == "SCCACHE_S3_USE_SSL")
            .unwrap()
            .1,
        "false"
    );
}

#[test]
fn a_server_ends_by_itself_only_when_told_and_with_s3_never_asks_instance_metadata() {
    let idle = |end| survival_vars(false, end);
    let said = |secs: &str| [("SCCACHE_IDLE_TIMEOUT".to_string(), secs.to_string())];
    assert_eq!(idle(IdleEnd::Never), said("0"));
    assert_eq!(idle(IdleEnd::AfterSecs(90)), said("90"));
    assert!(
        survival_vars(true, IdleEnd::Never)
            .contains(&("AWS_EC2_METADATA_DISABLED".to_string(), "true".to_string()))
    );
    assert_eq!(
        CI_KEY_ENV,
        [("CARGO_INCREMENTAL", "0"), ("CARGO_TERM_COLOR", "always")]
    );
}

#[test]
fn base_folders_are_absolute_once_each_and_the_manifest_paths_stay_verbatim() {
    let roots = ["/v/wt/a", "/v/wt/b/", "/v/wt/a", "rel/c", ""].map(String::from);
    let v = basedir_vars(&roots, false);
    assert_eq!(
        v[0],
        (
            "SCCACHE_BASEDIRS".to_string(),
            "/v/wt/a:/v/wt/b".to_string()
        )
    );
    assert_eq!(
        v[1],
        (
            "SCCACHE_BASEDIRS_VERBATIM_ENV_DEPS".to_string(),
            "CARGO_MANIFEST_DIR,CARGO_MANIFEST_PATH".to_string()
        )
    );
    let w = basedir_vars(
        &[
            r"C:\ci\a".to_string(),
            "D:/t/x/".to_string(),
            "/c/git".to_string(),
        ],
        true,
    );
    assert_eq!(w[0].1, r"C:\ci\a;D:/t/x");
    assert!(
        basedir_vars(&["/c/only".to_string()], true).is_empty()
            && basedir_vars(&[], false).is_empty()
    );
}

#[test]
fn the_prefix_is_one_per_runner_class() {
    assert_eq!(ci_prefix("macOS", "aarch64"), "paddock-ci/macOS-aarch64");
}

#[test]
fn every_declared_row_has_a_named_constant_and_the_nine_names_the_tools_typed_are_declared() {
    assert_eq!(
        NAMED.len(),
        DECLARED.len(),
        "each declared row has a `declared::PADDOCK_*` constant (the tools name a variable by it, never by a literal)"
    );
    for d in DECLARED {
        assert!(
            NAMED.iter().any(|n| n.name == d.name),
            "{} has no named constant",
            d.name
        );
    }
    for name in [
        "PADDOCK_APPROVAL_STAGE",
        "PADDOCK_APPROVAL_STAGE_FROM_REF",
        "PADDOCK_DEV_TOOL_STORE",
        "PADDOCK_JOB_NAME",
        "PADDOCK_RUN_ATTEMPT",
        "PADDOCK_SCCACHE_STATE",
        "PADDOCK_TEST_RUN",
    ] {
        assert!(declaration(name).is_some(), "{name} is declared");
    }
}

#[test]
fn a_declared_variable_is_set_for_a_child_by_its_declaration_and_nothing_else() {
    let mut cmd = paddock_env::command::command("prog");
    set_in_child(&mut cmd, PADDOCK_ZIP, "/a b/x.zip");
    set_in_child(&mut cmd, PADDOCK_OUT, std::path::Path::new("out"));
    let mut envs: Vec<(String, String)> = cmd
        .get_envs()
        .map(|(k, v)| {
            (
                k.to_string_lossy().into_owned(),
                v.unwrap().to_string_lossy().into_owned(),
            )
        })
        .collect();
    envs.sort();
    assert_eq!(
        envs,
        vec![
            ("PADDOCK_OUT".to_string(), "out".to_string()),
            ("PADDOCK_ZIP".to_string(), "/a b/x.zip".to_string())
        ],
        "the value is the one given, the name is the declaration's"
    );
}

/// The one definition of a release run (670; the shell kit's `release_reason` is gone): a tag ref, a rehearsal, or a download setting of 0
/// or one nobody knows. `local`, 1 and unset are branch runs.
#[test]
fn a_release_run_is_a_tag_a_rehearsal_or_a_strict_download_setting_and_nothing_else() {
    let why = |pairs: &[(&str, &str)]| {
        let mut v = MapVars::new();
        for (k, val) in pairs {
            v = v.with(k, val);
        }
        sccache::release_run(&v)
    };
    assert_eq!(why(&[]), None);
    assert!(
        why(&[("GITHUB_REF", "refs/tags/dyno-v1.2.0")])
            .unwrap()
            .contains("a tag run")
    );
    assert_eq!(why(&[("GITHUB_REF", "refs/heads/main")]), None);
    assert!(
        why(&[("PADDOCK_TAG_REHEARSAL", "1")])
            .unwrap()
            .contains("rehearsal")
    );
    assert_eq!(
        why(&[("PADDOCK_TAG_REHEARSAL", "yes")]),
        None,
        "an exact 1 only"
    );
    assert!(
        why(&[("PADDOCK_DEV_DOWNLOAD", "0")])
            .unwrap()
            .contains("PADDOCK_DEV_DOWNLOAD=0")
    );
    assert!(
        why(&[("PADDOCK_DEV_DOWNLOAD", "off")])
            .unwrap()
            .contains("unknown value counts as 0")
    );
    for branch in ["1", "local", ""] {
        assert_eq!(why(&[("PADDOCK_DEV_DOWNLOAD", branch)]), None, "{branch:?}");
    }
}

/// Planted for the live proof of roadmap 1994: it always fails, and the next commit takes it out.
#[test]
fn planted_red_for_the_live_proof_of_1994() {
    assert_eq!(ci_prefix("Linux", "x86_64"), "planted: roadmap 1994");
}
