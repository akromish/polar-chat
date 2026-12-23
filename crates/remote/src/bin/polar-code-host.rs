use anyhow::Result;
use polar_remote::daemon::{self, Place};
use polar_remote::wire::{BUILD, PROTOCOL};

const USAGE: &str = "\
Runs Polar Code's chats on this machine for the app on another one.

usage: polar-code-host <command>

  attach   talk to the app over stdin and stdout; the app runs this over ssh
  status   say whether the host is running and whether a chat is working
  stop     stop the host, and every chat that is working
  version  print the version";

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if let Some(bridge) = polar_mcp::bridge_args(&args) {
        return finish(polar_mcp::run_bridge(bridge));
    }
    finish(match args.get(1).map(String::as_str) {
        Some("attach") => Place::usual().and_then(|place| place.attach()),
        Some(daemon::DAEMON) => Place::usual().and_then(|place| place.run_daemon()),
        Some(daemon::ENVIRONMENT) => daemon::print_environment(),
        Some("status") => Place::usual().map(|place| status(&place)),
        Some("stop") => Place::usual().and_then(|place| stop(&place)),
        Some("version") => {
            println!("build {BUILD}, protocol {PROTOCOL}");
            Ok(())
        }
        _ => {
            eprintln!("{USAGE}");
            std::process::exit(64);
        }
    });
}

fn finish(result: Result<()>) {
    if let Err(error) = result {
        eprintln!("{error:#}");
        std::process::exit(1);
    }
}

fn status(place: &Place) {
    match place.status() {
        Some(status) => {
            let doing = match status.is_idle {
                true => "no chat is working",
                false => "a chat is working",
            };
            println!("running, {doing}, build {}", status.build);
        }
        None => println!("not running"),
    }
}

fn stop(place: &Place) -> Result<()> {
    if place.status().is_none() {
        println!("not running");
        return Ok(());
    }
    place.stop(false)?;
    println!("stopped");
    Ok(())
}
