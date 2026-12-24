    // Trial only: called as `test-watch`, run the arguments and leave with their exit code.
    if argv.first().and_then(|a| std::path::Path::new(a).file_stem()).is_some_and(|s| s == "test-watch") {
        let s = std::process::Command::new(&argv[1]).args(&argv[2..]).status().expect("the test starts");
        std::process::exit(s.code().unwrap_or(99));
    }
