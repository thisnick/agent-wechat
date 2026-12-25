//! `wx me`: read and edit the logged-in account's personal profile, own avatar,
//! Moments cover photo, personal QR code, and 24-hour personal text status.
use super::*;
use std::io::Read;
use wechat_media::MAX_PROFILE_IMAGE_INPUT_BYTES;

#[path = "me_status_cli.rs"]
pub(crate) mod status;

#[derive(clap::ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MeGenderArg {
    /// Male.
    Male,
    /// Female.
    Female,
}

impl MeGenderArg {
    fn as_str(self) -> &'static str {
        match self {
            Self::Male => "male",
            Self::Female => "female",
        }
    }
}

#[derive(clap::ValueEnum, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum MeQrStyleArg {
    /// Classic black-and-white QR code rendered locally from WeChat's URL.
    #[default]
    Classic,
    /// Colorful gradient QR code rendered locally from WeChat's URL.
    Colorful,
}

impl MeQrStyleArg {
    fn as_str(self) -> &'static str {
        match self {
            Self::Classic => "classic",
            Self::Colorful => "colorful",
        }
    }
}

#[derive(clap::Args, Default)]
pub(crate) struct MeSetArgs {
    /// New display nickname (non-empty, up to 64 UTF-8 bytes).
    #[arg(long)]
    nickname: Option<String>,
    /// New gender (male or female; WeChat does not allow clearing gender once set).
    #[arg(long, value_enum)]
    gender: Option<MeGenderArg>,
    /// New region country code or label.
    #[arg(long, conflicts_with = "clear_region")]
    country: Option<String>,
    /// New region province or state.
    #[arg(long, conflicts_with = "clear_region")]
    province: Option<String>,
    /// New region city.
    #[arg(long, conflicts_with = "clear_region")]
    city: Option<String>,
    /// Clear the account's region (country, province, and city).
    #[arg(long)]
    clear_region: bool,
    /// New personal signature ("What's Up", up to 60 half-width units).
    #[arg(long, conflicts_with = "clear_signature")]
    signature: Option<String>,
    /// Clear the personal signature ("What's Up").
    #[arg(long)]
    clear_signature: bool,
    /// New pat / "Tickle" suffix (up to 16 UTF-8 bytes).
    #[arg(long, conflicts_with = "clear_pat_suffix")]
    pat_suffix: Option<String>,
    /// Clear the pat / "Tickle" suffix.
    #[arg(long)]
    clear_pat_suffix: bool,
}

#[derive(Subcommand)]
pub(crate) enum MeCommand {
    /// Show the selected account's personal profile.
    Get {
        /// Fetch fresh profile fields from WeChat instead of using the cached projection.
        #[arg(long)]
        refresh: bool,
    },
    /// Update one or more personal profile fields (nickname, gender, region, signature, pat suffix).
    Set(MeSetArgs),
    /// Read or replace the account's own avatar image.
    Avatar {
        #[command(subcommand)]
        command: MeAvatarCommand,
    },
    /// Read or replace the account's Moments cover photo.
    Cover {
        #[command(subcommand)]
        command: MeCoverCommand,
    },
    /// Fetch or reset the account's personal QR code.
    #[command(args_conflicts_with_subcommands = true)]
    QrCode {
        #[command(subcommand)]
        command: Option<MeQrCommand>,
        /// Visual style to render: classic or colorful.
        #[arg(long, value_enum, default_value_t = MeQrStyleArg::Classic)]
        style: MeQrStyleArg,
        /// Save the QR code image (PNG or JPEG) to this new file.
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
    /// View, set, clear, or list icons for the account's 24-hour personal status.
    Status {
        #[command(subcommand)]
        command: Option<status::MeStatusCommand>,
    },
}

#[derive(Subcommand)]
pub(crate) enum MeAvatarCommand {
    /// Save the account's own avatar image to a new file.
    Get {
        /// File to create; an existing file is never replaced.
        #[arg(short, long)]
        output: PathBuf,
    },
    /// Upload a new own avatar image (JPEG, PNG, WebP, or GIF, up to 10 MiB).
    Set {
        /// Path to the image file, or `-` to read image bytes from stdin.
        path: PathBuf,
    },
}

#[derive(Subcommand)]
pub(crate) enum MeCoverCommand {
    /// Save the account's current Moments cover photo to a new file.
    Get {
        /// File to create; an existing file is never replaced.
        #[arg(short, long)]
        output: PathBuf,
    },
    /// Upload a new Moments cover photo (JPEG, PNG, WebP, or GIF, up to 10 MiB).
    Set {
        /// Path to the image file, or `-` to read image bytes from stdin.
        path: PathBuf,
        /// Optional vertical crop offset between -1.0 and 1.0 (0 = centered).
        #[arg(long, allow_hyphen_values = true)]
        offset: Option<f32>,
    },
}

#[derive(Subcommand)]
pub(crate) enum MeQrCommand {
    /// Revoke the previous personal QR code link and issue a new one.
    Reset {
        /// Visual style to render: classic or colorful.
        #[arg(long, value_enum, default_value_t = MeQrStyleArg::Classic)]
        style: MeQrStyleArg,
        /// Save the new QR code image (PNG or JPEG) to this new file.
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
}

pub(crate) fn read_image_input(path: &Path) -> Result<(Vec<u8>, &'static str)> {
    let mut bytes = Vec::new();
    let limit = (MAX_PROFILE_IMAGE_INPUT_BYTES + 1) as u64;
    if path == Path::new("-") {
        std::io::stdin()
            .take(limit)
            .read_to_end(&mut bytes)
            .context("failed to read image bytes from stdin")?;
    } else {
        let file = std::fs::File::open(path)
            .with_context(|| format!("could not open image file {}", path.display()))?;
        file.take(limit)
            .read_to_end(&mut bytes)
            .with_context(|| format!("failed to read image file {}", path.display()))?;
    }
    if bytes.is_empty() {
        bail!("image input is empty");
    }
    if bytes.len() > MAX_PROFILE_IMAGE_INPUT_BYTES {
        bail!("image exceeds the 10 MiB profile image limit");
    }
    let mime = match bytes.as_slice() {
        [0xff, 0xd8, 0xff, ..] => "image/jpeg",
        [0x89, b'P', b'N', b'G', ..] => "image/png",
        [b'G', b'I', b'F', b'8', ..] => "image/gif",
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => "image/webp",
        _ => "application/octet-stream",
    };
    Ok((bytes, mime))
}

fn percent_decode_header(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3])
                .ok()
                .and_then(|s| u8::from_str_radix(s, 16).ok());
            if let Some(byte) = hex {
                out.push(byte);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| raw.to_owned())
}

fn needs_region_merge(args: &MeSetArgs) -> bool {
    if args.clear_region {
        return false;
    }
    let count = usize::from(args.country.is_some())
        + usize::from(args.province.is_some())
        + usize::from(args.city.is_some());
    count == 1 || count == 2
}

fn build_patch_body(args: MeSetArgs, existing_region: Option<(&str, &str, &str)>) -> Result<Value> {
    let mut map = serde_json::Map::new();
    if let Some(name) = args.nickname {
        map.insert("nickname".into(), json!(name));
    }
    if let Some(gender) = args.gender {
        map.insert("gender".into(), json!(gender.as_str()));
    }
    if args.clear_region {
        map.insert(
            "region".into(),
            json!({ "country": "", "province": "", "city": "" }),
        );
    } else if args.country.is_some() || args.province.is_some() || args.city.is_some() {
        let (base_country, base_province, base_city) = existing_region.unwrap_or(("", "", ""));
        map.insert(
            "region".into(),
            json!({
                "country": args.country.unwrap_or_else(|| base_country.to_owned()),
                "province": args.province.unwrap_or_else(|| base_province.to_owned()),
                "city": args.city.unwrap_or_else(|| base_city.to_owned()),
            }),
        );
    }
    if args.clear_signature {
        map.insert("signature".into(), json!(""));
    } else if let Some(sig) = args.signature {
        map.insert("signature".into(), json!(sig));
    }
    if args.clear_pat_suffix {
        map.insert("patSuffix".into(), json!(""));
    } else if let Some(pat) = args.pat_suffix {
        map.insert("patSuffix".into(), json!(pat));
    }
    if map.is_empty() {
        bail!("specify at least one field to update (see `wx me set --help`)");
    }
    Ok(Value::Object(map))
}

async fn run_qr(
    r: &Remote,
    reset: bool,
    style: MeQrStyleArg,
    output: Option<PathBuf>,
) -> Result<Value> {
    if let Some(ref dest) = output {
        downloads_cli::check_output_noclobber(dest)?;
    }
    let endpoint = if reset {
        format!("profile/qr-code/reset?style={}", style.as_str())
    } else {
        format!("profile/qr-code?style={}", style.as_str())
    };
    let path = r.path(&endpoint)?;
    let method = if reset {
        reqwest::Method::POST
    } else {
        reqwest::Method::GET
    };
    let response = r.response(method, &path, None, None).await?;
    let url = response
        .headers()
        .get("x-qr-code-url")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let footer = response
        .headers()
        .get("x-qr-code-footer")
        .and_then(|v| v.to_str().ok())
        .map(percent_decode_header);
    let content_type = response
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("image/png")
        .to_owned();
    let bytes = bounded_bytes(response, 4 * 1024 * 1024).await?;
    if let Some(ref dest) = output {
        private_output(dest, &bytes)?;
    }
    Ok(json!({
        "reset": reset,
        "style": style.as_str(),
        "url": url,
        "footer": footer,
        "contentType": content_type,
        "byteLength": bytes.len(),
        "output": output,
    }))
}

impl Remote {
    pub(crate) async fn put_bytes(
        &self,
        path: &str,
        bytes: Vec<u8>,
        content_type: &str,
    ) -> Result<Value> {
        let response = self
            .http
            .put(self.base.join(path)?)
            .bearer_auth(self.bearer_token())
            .header("content-type", content_type)
            .timeout(std::time::Duration::from_secs(120))
            .body(bytes)
            .send()
            .await?;
        if !response.status().is_success() {
            let status = response.status();
            let error: Value = response.json().await.unwrap_or(Value::Null);
            return Err(outcome::daemon_failure(status, &error));
        }
        let body = bounded_bytes(response, 32 * 1024 * 1024).await?;
        Ok(serde_json::from_slice(&body)?)
    }
}

pub(crate) async fn run(
    r: &Remote,
    command: Option<MeCommand>,
    output: Output,
) -> Result<Option<Value>> {
    let command = command.unwrap_or(MeCommand::Get { refresh: false });
    if let MeCommand::Status { command } = command {
        status::run(r, command, output).await?;
        return Ok(None);
    }
    let value: Value = match command {
        MeCommand::Status { .. } => unreachable!(),
        MeCommand::Get { refresh } => {
            let suffix = if refresh {
                "profile?refresh=true"
            } else {
                "profile"
            };
            r.get(&r.path(suffix)?).await?
        }
        MeCommand::Set(args) => {
            let existing = if needs_region_merge(&args) {
                let current = r.get(&r.path("profile")?).await?;
                let region = &current["region"];
                Some((
                    region["country"].as_str().unwrap_or_default().to_owned(),
                    region["province"].as_str().unwrap_or_default().to_owned(),
                    region["city"].as_str().unwrap_or_default().to_owned(),
                ))
            } else {
                None
            };
            let existing_refs = existing
                .as_ref()
                .map(|(c, p, city)| (c.as_str(), p.as_str(), city.as_str()));
            let body = build_patch_body(args, existing_refs)?;
            r.request(
                reqwest::Method::PATCH,
                &r.path("profile")?,
                Some(body),
                None,
            )
            .await?
        }
        MeCommand::Avatar { command } => match command {
            MeAvatarCommand::Get { output } => {
                downloads_cli::check_output_noclobber(&output)?;
                let path = r.path("profile/avatar")?;
                let response = r.response(reqwest::Method::GET, &path, None, None).await?;
                let content_type = response
                    .headers()
                    .get("content-type")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("image/jpeg")
                    .to_owned();
                let bytes = bounded_bytes(response, 16 * 1024 * 1024).await?;
                private_output(&output, &bytes)?;
                json!({
                    "output": output,
                    "contentType": content_type,
                    "byteLength": bytes.len(),
                })
            }
            MeAvatarCommand::Set { path } => {
                let (bytes, mime) = read_image_input(&path)?;
                r.put_bytes(&r.path("profile/avatar")?, bytes, mime).await?
            }
        },
        MeCommand::Cover { command } => match command {
            MeCoverCommand::Get { output } => {
                downloads_cli::check_output_noclobber(&output)?;
                let path = r.path("profile/cover")?;
                let response = r.response(reqwest::Method::GET, &path, None, None).await?;
                let content_type = response
                    .headers()
                    .get("content-type")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("image/jpeg")
                    .to_owned();
                let bytes = bounded_bytes(response, 16 * 1024 * 1024).await?;
                private_output(&output, &bytes)?;
                json!({
                    "output": output,
                    "contentType": content_type,
                    "byteLength": bytes.len(),
                })
            }
            MeCoverCommand::Set { path, offset } => {
                if let Some(v) = offset {
                    if !v.is_finite() || !(-1.0..=1.0).contains(&v) {
                        bail!("--offset must be between -1.0 and 1.0");
                    }
                }
                let (bytes, mime) = read_image_input(&path)?;
                let suffix = match offset {
                    Some(v) => format!("profile/cover?offset={v}"),
                    None => "profile/cover".into(),
                };
                r.put_bytes(&r.path(&suffix)?, bytes, mime).await?
            }
        },
        MeCommand::QrCode {
            command,
            style,
            output,
        } => match command {
            Some(MeQrCommand::Reset { style, output }) => run_qr(r, true, style, output).await?,
            None => run_qr(r, false, style, output).await?,
        },
    };
    Ok(Some(value))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_wx_me_subcommands_and_builds_patch_payload() {
        let parsed = Cli::try_parse_from([
            "wx",
            "me",
            "set",
            "--nickname",
            "Bot",
            "--gender",
            "female",
            "--country",
            "US",
            "--province",
            "California",
            "--city",
            "San Francisco",
            "--signature",
            "Hello",
            "--pat-suffix",
            "coffee",
        ])
        .unwrap();
        assert!(matches!(
            parsed.command,
            Command::Me {
                command: Some(MeCommand::Set(_))
            }
        ));

        let body = build_patch_body(
            MeSetArgs {
                nickname: Some("Bot".into()),
                gender: Some(MeGenderArg::Female),
                country: Some("US".into()),
                province: Some("California".into()),
                city: Some("San Francisco".into()),
                signature: Some("Hello".into()),
                pat_suffix: Some("coffee".into()),
                ..Default::default()
            },
            None,
        )
        .unwrap();
        assert_eq!(body["nickname"], "Bot");
        assert_eq!(body["gender"], "female");
        assert_eq!(body["region"]["city"], "San Francisco");
        assert_eq!(body["signature"], "Hello");
        assert_eq!(body["patSuffix"], "coffee");

        // Partial region flags preserve existing country and province.
        let partial = MeSetArgs {
            city: Some("Seattle".into()),
            ..Default::default()
        };
        assert!(needs_region_merge(&partial));
        let merged = build_patch_body(partial, Some(("US", "Washington", "Tacoma"))).unwrap();
        assert_eq!(merged["region"]["country"], "US");
        assert_eq!(merged["region"]["province"], "Washington");
        assert_eq!(merged["region"]["city"], "Seattle");

        // Flags placed before `reset` are rejected instead of silently dropped.
        assert!(
            Cli::try_parse_from(["wx", "me", "qr-code", "--output", "qr.png", "reset"]).is_err()
        );
        assert!(
            Cli::try_parse_from(["wx", "me", "qr-code", "reset", "--output", "qr.png"]).is_ok()
        );

        // UTF-8 percent-encoded QR footer headers decode cleanly.
        assert_eq!(
            percent_decode_header("%E6%89%AB%E4%B8%80%E6%89%AB 100%25"),
            "扫一扫 100%"
        );

        assert!(build_patch_body(MeSetArgs::default(), None).is_err());
    }
}
