use anyhow::{Context, Result, ensure};
use clap::{Args, Parser, Subcommand};
use product_images::{
    audit::Inspection,
    batch::{self, Controls, Input, Job, Progress},
    hub, imaging,
    model::{Device, Options, profile},
    preset::{Anchor, Format, Preset, Size, Upscale, parse_color, parse_dimensions},
    shopify::{Store, inspect_catalog},
};
use std::{
    io::{IsTerminal, Read, Write},
    path::PathBuf,
};

#[cfg(feature = "desktop")]
use product_images::ui;

#[derive(Parser)]
#[command(
    version,
    about = "Luxor Product Images · local AI cutouts and batch normalization"
)]
struct Cli {
    #[command(subcommand)]
    action: Option<Action>,
}

#[derive(Subcommand)]
enum Action {
    /// Launch the desktop with optional initial files, folders or a model.
    #[cfg(feature = "desktop")]
    Gui {
        #[arg(long)]
        model: Option<String>,
        /// Check that the desktop can render a few frames and exit.
        #[arg(long)]
        smoke_test: bool,
        paths: Vec<PathBuf>,
    },
    /// Check dimensions, alignment, visible bounds, format and transparency.
    Audit {
        #[command(flatten)]
        settings: Settings,
        #[arg(required = true)]
        paths: Vec<PathBuf>,
    },
    /// Read and audit a Shopify catalog. No listing changes. Prints one JSON object per photo.
    Shopify {
        /// Store ID, myshopify.com domain or Shopify admin store URL. Use mock.shop for the demo.
        shop: String,
        /// Read an Admin access token from a pipe. Default: published products without a token.
        #[arg(long)]
        admin_token_stdin: bool,
        /// List product and media IDs without downloading the photos.
        #[arg(long)]
        catalog_only: bool,
        /// Return at most this many photos from the catalog.
        #[arg(long)]
        limit: Option<usize>,
        #[command(flatten)]
        settings: Settings,
    },
    /// Write native cutouts, normalized images and a report into a new directory.
    Run {
        #[command(flatten)]
        settings: Settings,
        #[command(flatten)]
        inference: Inference,
        #[arg(short, long)]
        output: PathBuf,
        /// Recheck source, model, settings and output hashes, then continue.
        #[arg(long)]
        resume: bool,
        #[arg(required = true)]
        paths: Vec<PathBuf>,
    },
    /// Save a reusable JSON layout.
    Preset {
        #[command(flatten)]
        settings: Settings,
        output: PathBuf,
    },
    /// Cache a public Hugging Face ONNX file for offline use.
    Fetch {
        source: String,
        #[arg(long)]
        sha256: Option<String>,
    },
    /// Check which ONNX providers ran a cutout on one test photo. No photo is saved.
    Profile {
        /// Built-in ONNX model, local file, model directory or Hub reference.
        #[arg(long, short)]
        model: String,
        #[arg(long)]
        sha256: Option<String>,
        #[arg(long, value_enum, default_value = "cpu")]
        device: Device,
        #[arg(long, default_value = "4")]
        threads: usize,
        photo: PathBuf,
    },
}

#[derive(Args, Default)]
struct Inference {
    /// alpha, frame, birefnet-512, birefnet, modnet, local .onnx/model.json or hf://owner/model@revision/path.onnx
    #[arg(long, short, default_value = "alpha", conflicts_with = "adapter")]
    model: String,
    /// Explicitly trusted executable: program input.png mask.png
    #[arg(long)]
    adapter: Option<PathBuf>,
    /// Optional pinned checksum of the ONNX file.
    #[arg(long)]
    sha256: Option<String>,
    #[arg(long, value_enum, default_value = "cpu")]
    device: Device,
    #[arg(long, default_value = "4")]
    threads: usize,
    /// Skip the model for files with fully transparent pixels.
    #[arg(long)]
    keep_alpha: bool,
}

#[derive(Args, Default)]
struct Settings {
    /// Base JSON layout; flags override the file.
    #[arg(long)]
    preset: Option<PathBuf>,
    /// Canvas in pixels, e.g. 2000x2000.
    #[arg(long,value_parser=parse_dimensions)]
    canvas: Option<[u32; 2]>,
    /// Subject longest side, in pixels. Default 1700.
    #[arg(long,conflicts_with_all=["fit","fill"])]
    subject: Option<u32>,
    /// Percentage of the available canvas to fill.
    #[arg(long, conflicts_with = "fit")]
    fill: Option<u32>,
    /// Proportionally fit the subject into WIDTHxHEIGHT.
    #[arg(long,value_parser=parse_dimensions)]
    fit: Option<[u32; 2]>,
    #[arg(long)]
    margin: Option<u32>,
    #[arg(long)]
    horizontal: Option<Anchor>,
    #[arg(long)]
    vertical: Option<Anchor>,
    /// transparent, white, black or a custom RRGGBB hex color.
    #[arg(long)]
    background: Option<String>,
    #[arg(long)]
    format: Option<Format>,
    #[arg(long)]
    quality: Option<u8>,
    #[arg(long)]
    upscale: Option<Upscale>,
    /// Enlargement warning / hold threshold, in percent.
    #[arg(long)]
    limit_percent: Option<u32>,
}

impl Settings {
    fn resolve(self) -> Result<Preset> {
        let mut p = self
            .preset
            .as_deref()
            .map(Preset::load)
            .transpose()?
            .unwrap_or_default();
        if let Some(v) = self.canvas {
            p.canvas = v;
        }
        if let Some(v) = self.subject {
            p.subject = Size::Longest(v);
        }
        if let Some(v) = self.fit {
            p.subject = Size::Fit(v);
        }
        if let Some(v) = self.fill {
            p.subject = Size::Percent(v);
        }
        if let Some(v) = self.background {
            p.background = parse_color(&v)?;
        }
        if let Some(v) = self.limit_percent {
            p.limit_percent = v;
        }
        p.margin = self.margin.unwrap_or(p.margin);
        p.horizontal = self.horizontal.unwrap_or(p.horizontal);
        p.vertical = self.vertical.unwrap_or(p.vertical);
        p.format = self.format.unwrap_or(p.format);
        p.quality = self.quality.unwrap_or(p.quality);
        p.upscale = self.upscale.unwrap_or(p.upscale);
        p.bounds()?;
        Ok(p)
    }
}

fn main() -> Result<()> {
    // SAFETY: this is the first operation in the single-threaded executable,
    // before the GUI, workers, or dynamically loaded runtime can read the
    // environment. The ORT session API alone is too late for startup events.
    unsafe { std::env::set_var("ORT_DISABLE_TELEMETRY", "1") };
    let cli = Cli::parse();
    match cli.action {
        #[cfg(feature = "desktop")]
        None => ui::open(Vec::new(), None)?,
        #[cfg(not(feature = "desktop"))]
        None => {
            use clap::CommandFactory;
            Cli::command().print_help()?;
        }
        #[cfg(feature = "desktop")]
        Some(Action::Gui {
            model,
            paths,
            smoke_test,
        }) => ui::launch(paths, model, smoke_test)?,
        Some(Action::Fetch { source, sha256 }) => {
            let model = hub::fetch(&source, sha256.as_deref(), &mut |msg| eprintln!("{msg}"))?;
            println!("{}", model.display());
        }
        Some(Action::Profile {
            model,
            sha256,
            device,
            threads,
            photo,
        }) => {
            let options = Options {
                model,
                sha256,
                device,
                threads,
                ..Default::default()
            };
            let result = profile(
                &options,
                imaging::read_image(&photo)?.into_rgba8(),
                &mut |msg| eprintln!("{msg}"),
            )?;
            println!("{}", serde_json::to_string_pretty(&result)?);
            ensure!(
                result.requested_provider_observed,
                "No compute kernels were reported for {}. Check the runtime and model for CPU fallback.",
                result.requested_provider
            );
        }
        Some(Action::Preset { settings, output }) => {
            let preset = settings.resolve()?;
            batch::write_new(&output, |w| {
                serde_json::to_writer_pretty(&mut *w, &preset)?;
                writeln!(w)?;
                Ok(())
            })?;
        }
        Some(Action::Audit { paths, settings }) => {
            let p = settings.resolve()?;
            let mut errors = 0;
            for path in batch::discover(&paths)? {
                let row = match Inspection::read(&path, p.background) {
                    Ok((inspection, _)) => {
                        serde_json::json!({"path":path,"inspection":inspection,"audit":inspection.compare(&p)?})
                    }
                    Err(e) => {
                        errors += 1;
                        serde_json::json!({"path":path,"error":e.to_string()})
                    }
                };
                println!("{row}");
            }
            ensure!(errors == 0, "{errors} images could not be checked");
        }
        Some(Action::Shopify {
            shop,
            admin_token_stdin,
            catalog_only,
            limit,
            settings,
        }) => {
            let p = settings.resolve()?;
            let ctrl = Controls::default();
            let store = if admin_token_stdin {
                ensure!(
                    !std::io::stdin().is_terminal(),
                    "Pipe a token from your secret manager or use the password field in the desktop app"
                );
                let mut token = zeroize::Zeroizing::new(String::new());
                std::io::stdin().take(4097).read_to_string(&mut token)?;
                Store::new(&shop, std::mem::take(&mut *token))?
            } else {
                Store::published(&shop)?
            };
            let mut pages = 0;
            let catalog = store.catalog_with_coverage(&ctrl, |_| pages += 1)?;
            let listings = catalog.photos;
            let count = limit.unwrap_or(listings.len()).min(listings.len());
            eprintln!(
                "{} products ({} without photos) · {} catalog photos on {pages} product pages · {} media IDs · reading {count}",
                catalog.coverage.products,
                catalog.coverage.without_images.len(),
                listings.len(),
                catalog.coverage.unique_media
            );
            let mut errors = 0;
            let mut stdout = std::io::stdout().lock();
            let metadata = |row: &product_images::shopify::Listing| {
                serde_json::json!({"store":store.domain(),"product_id":row.product_id,
                    "media_id":row.media_id,"title":row.title,"handle":row.handle,"position":row.position,
                    "first_photo":row.first_photo,"uses":row.uses,
                    "revision":row.revision,"available":row.url.is_some()})
            };
            if catalog_only {
                for row in &listings[..count] {
                    writeln!(stdout, "{}", metadata(row))?;
                }
            } else {
                inspect_catalog(
                    &store,
                    &listings[..count],
                    p.background,
                    &ctrl,
                    |_, row, checked| {
                        let mut result = metadata(row);
                        match checked {
                            Ok((input, info)) => {
                                result["audit"] = serde_json::to_value(info.compare(&p)?)?;
                                result["input"] = serde_json::to_value(input)?;
                                result["inspection"] = serde_json::to_value(info)?;
                            }
                            Err(e) => {
                                errors += 1;
                                result["error"] = format!("{e:#}").into();
                            }
                        }
                        writeln!(stdout, "{result}")?;
                        Ok(())
                    },
                )?;
            }
            ensure!(errors == 0, "{errors} photos could not be checked");
        }
        Some(Action::Run {
            settings,
            inference,
            paths,
            output,
            resume,
        }) => {
            let inputs = batch::discover(&paths)?
                .into_iter()
                .map(Input::local)
                .collect();
            let Inference {
                model,
                adapter,
                device,
                threads,
                sha256,
                keep_alpha,
            } = inference;
            let options = Options {
                model,
                adapter,
                device,
                threads,
                sha256,
                keep_alpha,
            };
            let job = Job {
                inputs,
                output,
                preset: settings.resolve()?,
                options,
                resume,
            };
            let result = job
                .run(&Controls::default(), |event| match event {
                    Progress::Started => {}
                    Progress::Message(text) => eprintln!("{text}"),
                    Progress::Item(item) => {
                        if let Some(err) = &item.error {
                            eprintln!("  Error: {err}");
                        }
                        if let Some(g) = &item.geometry {
                            for warning in &g.warnings {
                                eprintln!("  {warning}");
                            }
                        }
                    }
                })
                .context("Processing images")?;
            println!(
                "{} ready ({} resumed) · {} warnings · {} failed",
                result.saved, result.skipped, result.warned, result.failed
            );
            ensure!(
                result.failed == 0,
                "See report.jsonl for the affected files."
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn all_subcommands_have_unambiguous_flags() {
        Cli::command().debug_assert();
    }

    #[test]
    fn shopify_count_and_enlargement_limit_are_independent() {
        let cli = Cli::try_parse_from([
            "product-images",
            "shopify",
            "mock.shop",
            "--limit",
            "3",
            "--limit-percent",
            "18",
            "--catalog-only",
        ])
        .unwrap();
        let Some(Action::Shopify {
            limit,
            settings,
            catalog_only,
            ..
        }) = cli.action
        else {
            panic!("Expected the Shopify command")
        };
        assert_eq!(limit, Some(3));
        assert_eq!(settings.resolve().unwrap().limit_percent, 18);
        assert!(catalog_only);
    }
}
