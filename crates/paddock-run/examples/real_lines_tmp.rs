use paddock_run::rules::{decide, file::Rules, input::ToolCall, see::Machine};
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let lines: Vec<String> =
        serde_json::from_str(&std::fs::read_to_string(&a[1]).unwrap()).unwrap();
    let rules = Rules::parse(&std::fs::read_to_string(&a[2]).unwrap()).unwrap();
    let see = Machine::new(a[3].clone().into());
    let mut out = Vec::new();
    let t = std::time::Instant::now();
    for l in lines {
        let call = ToolCall {
            tool_name: "Bash".into(),
            command: Some(l),
            file_path: None,
            cwd: Some(a[4].clone()),
            agent_id: Some("a".into()),
            agent_type: None,
        };
        out.push(decide(&call, &rules, &see).map(|d| (d.rule, d.reason)));
    }
    eprintln!("{:?}", t.elapsed());
    std::fs::write(&a[5], serde_json::to_string(&out).unwrap()).unwrap();
}
