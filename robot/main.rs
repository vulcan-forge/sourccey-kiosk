#[cfg(any(target_os = "linux", test))]
mod device_mcp;
#[cfg(target_os = "linux")]
mod service;

fn main() -> std::io::Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    #[cfg(target_os = "linux")]
    if args == ["--device-stats"] {
        println!("{}", sourccey_host::telemetry::device::snapshot());
        return Ok(());
    }
    #[cfg(target_os = "linux")]
    if args == ["--device-stats-mcp"] {
        return device_mcp::serve(
            std::io::stdin().lock(),
            std::io::stdout().lock(),
            sourccey_host::telemetry::device::snapshot,
        );
    }
    if args == ["--self-test"] {
        let mut buf = Vec::new();
        let mut state = [None; 16];
        state[12] = Some(0.);
        let data = serde_json::json!({"schema_version":1,"host_time_ms":1});
        sourccey_host::networking::encode_observation(&mut buf, &state, &[], &data, false)
            .map_err(std::io::Error::other)?;
        let _socket = sourccey_host::lan::Socket::commands("inproc://self-test")?;
        println!(
            "Native host {} protocol 3, observation codec and libzmq OK. No hardware opened.",
            env!("CARGO_PKG_VERSION")
        );
        return Ok(());
    }
    if args == ["--schema"] {
        println!(
            "{}",
            serde_json::json!({"model":"Sourccey","protocol_version":3,"observation.state":sourccey_host::networking::COLUMNS,
            "action":sourccey_host::networking::COLUMNS.iter().chain(sourccey_host::networking::FLAGS.iter()).collect::<Vec<_>>() })
        );
        return Ok(());
    }
    #[cfg(target_os = "linux")]
    if !args.is_empty() {
        return service::run(&args);
    }
    Err(std::io::Error::other(
        "Usage: sourccey-host --self-test | --schema | --device-stats | --device-stats-mcp | --standalone (Pi only)",
    ))
}
