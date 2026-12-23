use std::io;

use polar_mcp::{SERVER_INFO, ToolOutput, app_tools, serve};

const PAGE: &str = "Page: Example Domain\nURL: https://example.com/\n- heading \"Example Domain\" [level=1]\n- text: \"This domain is for use in documentation examples without needing permission.\"\n- link \"Learn more\" [href=https://iana.org/domains/example] [ref=e1]";

fn main() -> anyhow::Result<()> {
    let stdin = io::stdin();
    serve(
        stdin.lock(),
        io::stdout(),
        SERVER_INFO,
        &app_tools(),
        |name, _| match name {
            "browser_navigate" | "browser_snapshot" | "browser_back" => ToolOutput::text(PAGE),
            "plan_update" => ToolOutput::text("The user sees the list."),
            _ => ToolOutput::text("Done."),
        },
    )
}
