//! M0 Technical Verification CLI for Glacier LINE Backuper (GLB).
//!
//! Answers the core M0 validation questions from `glb-desktop.md` §9:
//! 1. Can Chrome for Testing + unpacked LINE extension load & log in via QR code?
//! 2. Does `--headless=new` work with the LINE extension, or is headed/offscreen required?
//! 3. Can QR code be captured via CDP / DOM so GLB can display it inside its own window?
//! 4. What fields exist in DOM vs IndexedDB (message IDs, timestamps, media URLs)?
//! 5. Are messages received while Chromium is CLOSED synced upon next launch?

use anyhow::Result;
use clap::{Parser, Subcommand, ValueEnum};
use glb_collector_chrome::{
    LaunchOptions, LineBrowserSession, WindowMode, ensure_chrome_for_testing, ensure_line_extension,
};
use std::fs;
use std::io::{self, BufRead, Write};
use std::path::PathBuf;
use tracing::info;

#[derive(Parser)]
#[command(
    name = "glb-poc",
    about = "GLB M0 Technical Spike: Chrome for Testing + LINE Extension CDP verifier"
)]
struct Cli {
    /// Directory to store downloaded Chrome for Testing, unpacked extension, profile, and outputs.
    #[arg(long, default_value = ".glb-poc-data")]
    data_dir: PathBuf,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Clone, Copy, ValueEnum)]
enum ModeArg {
    Headed,
    HeadlessNew,
    Offscreen,
}

impl From<ModeArg> for WindowMode {
    fn from(m: ModeArg) -> Self {
        match m {
            ModeArg::Headed => WindowMode::Headed,
            ModeArg::HeadlessNew => WindowMode::HeadlessNew,
            ModeArg::Offscreen => WindowMode::Offscreen,
        }
    }
}

#[derive(Subcommand)]
enum Commands {
    /// Download Chrome for Testing and the official LINE extension without launching the browser.
    Provision {
        /// Force re-downloading the LINE CRX from Chrome Web Store.
        #[arg(long)]
        refresh_extension: bool,
    },

    /// Launch Chrome for Testing with LINE extension and enter an interactive M0 inspection REPL.
    Run {
        /// Window mode to test (`headed`, `headless-new`, or `offscreen`).
        #[arg(long, value_enum, default_value = "headed")]
        mode: ModeArg,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info,chromiumoxide=error".into()),
        )
        .init();

    let cli = Cli::parse();
    let runtime_dir = cli.data_dir.join("runtime");
    let profile_dir = cli.data_dir.join("profile");
    let output_dir = cli.data_dir.join("out");
    fs::create_dir_all(&output_dir)?;

    match cli.command {
        Commands::Provision { refresh_extension } => {
            let chrome_bin = ensure_chrome_for_testing(&runtime_dir).await?;
            let ext_dir = ensure_line_extension(&runtime_dir, refresh_extension).await?;
            info!("Provisioning complete!");
            info!("  Chrome binary : {}", chrome_bin.display());
            info!("  LINE extension: {}", ext_dir.display());
        }
        Commands::Run { mode } => {
            let chrome_bin = ensure_chrome_for_testing(&runtime_dir).await?;
            let ext_dir = ensure_line_extension(&runtime_dir, false).await?;

            let session = LineBrowserSession::launch(LaunchOptions {
                chrome_executable: chrome_bin,
                extension_dir: ext_dir,
                user_data_dir: profile_dir,
                window_mode: mode.into(),
            })
            .await?;

            let page = session.open_line_page().await?;

            // Perform initial probe + screenshot automatically
            let shot_path = output_dir.join("01_initial.png");
            session.save_screenshot(&page, &shot_path).await?;
            let report = session.probe_runtime(&page).await?;
            let report_path = output_dir.join("probe_initial.json");
            fs::write(&report_path, serde_json::to_string_pretty(&report)?)?;
            info!("Initial runtime probe saved to {}", report_path.display());

            println!("\n========================================================");
            println!(" GLB M0 Interactive Verification Console");
            println!(" Extension URL : {}/index.html", session.extension_origin);
            println!(" Outputs dir   : {}", output_dir.display());
            println!("--------------------------------------------------------");
            println!(" Commands:");
            println!("   probe      - Inspect IndexedDB, localStorage, and DOM summary");
            println!("   shot       - Capture full-page PNG screenshot (tests QR / headless)");
            println!("   dom        - Dump sanitized DOM tree (no personal message text)");
            println!("   eval <js>  - Evaluate custom JS expression on the LINE page");
            println!("   quit       - Cleanly close browser (persisting login session)");
            println!("========================================================\n");
            println!("⚠️  NOTE: Logging into LINE extension shares the PC login slot.");
            println!("    If your macOS LINE PC app is currently logged in, logging in here");
            println!("    will sign out your macOS LINE PC app.\n");

            let stdin = io::stdin();
            let mut counter = 2u32;
            loop {
                print!("glb-poc> ");
                io::stdout().flush()?;

                let mut line = String::new();
                if stdin.lock().read_line(&mut line)? == 0 {
                    break;
                }
                let input = line.trim();
                if input.is_empty() {
                    continue;
                }

                if input == "quit" || input == "exit" {
                    break;
                } else if input == "probe" {
                    match session.probe_runtime(&page).await {
                        Ok(rep) => {
                            let json = serde_json::to_string_pretty(&rep)?;
                            println!("{json}");
                            let p = output_dir.join(format!("probe_{counter:02}.json"));
                            fs::write(&p, json)?;
                            counter += 1;
                            info!("Saved to {}", p.display());
                        }
                        Err(e) => eprintln!("Probe error: {e:#}"),
                    }
                } else if input == "shot" {
                    let p = output_dir.join(format!("{counter:02}_screenshot.png"));
                    counter += 1;
                    if let Err(e) = session.save_screenshot(&page, &p).await {
                        eprintln!("Screenshot error: {e:#}");
                    }
                } else if input == "dom" {
                    match session.dump_sanitized_dom(&page).await {
                        Ok(tree) => {
                            let p = output_dir.join(format!("sanitized_dom_{counter:02}.json"));
                            counter += 1;
                            fs::write(&p, serde_json::to_string_pretty(&tree)?)?;
                            info!("Sanitized DOM tree saved to {}", p.display());
                        }
                        Err(e) => eprintln!("DOM dump error: {e:#}"),
                    }
                } else if let Some(expr) = input.strip_prefix("eval ") {
                    match page.evaluate(expr).await {
                        Ok(res) => match res.into_value::<serde_json::Value>() {
                            Ok(val) => println!("{}", serde_json::to_string_pretty(&val)?),
                            Err(e) => println!("(Evaluated, non-JSON return: {e})"),
                        },
                        Err(e) => eprintln!("JS eval error: {e:#}"),
                    }
                } else {
                    println!(
                        "Unknown command: '{input}'. Available: probe, shot, dom, eval <js>, quit"
                    );
                }
            }

            info!("Closing Chrome for Testing cleanly...");
            session.close().await;
        }
    }

    Ok(())
}
