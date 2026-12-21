use std::io;

use polar_mcp::{SERVER_INFO, ToolOutput, browser_tools, serve};

const PAGE: &str = "Page: Example Domain\nURL: https://example.com/\n- heading \"Example Domain\" [level=1]\n- text: \"This domain is for use in documentation examples without needing permission.\"\n- link \"Learn more\" [href=https://iana.org/domains/example] [ref=e1]";

fn main() -> anyhow::Result<()> {
    let stdin = io::stdin();
    serve(
        stdin.lock(),
        io::stdout(),
        SERVER_INFO,
        &browser_tools(),
        |name, _| match name {
            "browser_navigate" | "browser_snapshot" | "browser_back" => ToolOutput::text(PAGE),
            _ => ToolOutput::text("Done."),
        },
    )
}
