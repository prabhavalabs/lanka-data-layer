//! `lanka civic portraits fetch` (13 §2.3, track C3): the curator's pinned
//! photos into the blob store as an original and two square WebP derivatives.
//! Two rights classes, never mixed:
//!
//! - **`free_licence`**: a Wikimedia Commons file. The licence is read from
//!   the file's Commons metadata (`imageinfo` with `extmetadata`) on every
//!   fetch, never assumed. Allowed: public domain, CC0, CC BY, CC BY-SA and
//!   GODL-India, each with an artist and a licence URL. Anything else (NC,
//!   ND, fair use, no licence, no artist) leaves the person on initials, and
//!   removes a portrait that was stored under a licence that has since
//!   changed.
//! - **`official_all_rights_reserved`**: the official member photo the
//!   Parliament of Sri Lanka publishes on parliament.lk. The site states no
//!   reuse licence ("Copyright © The Parliament of Sri Lanka. All Rights
//!   Reserved."), so it is stored as exactly that, with the publisher, a
//!   rights statement and the basis for using it (the owner's decision), and
//!   served only while `official_portraits` in `portraits.yaml` is `shown`
//!   ([`apply_switch`]). It is never labelled public domain or CC.

use std::io::Cursor;
use std::sync::LazyLock;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use bytes::Bytes;
use chrono::NaiveDate;
use image::{DynamicImage, ImageDecoder, ImageEncoder, ImageReader, imageops::FilterType};
use lanka_store::{BlobStore, Ns};
use regex::Regex;
use serde::Serialize;
use sqlx::PgPool;

use super::persons::{PortraitDef, Registry};

/// Sizes of the derivatives, in pixels (square).
pub const SIZES: [u32; 2] = [96, 256];

/// `civic.person_media.rights_class` of a Commons file under a free licence.
pub const FREE_LICENCE: &str = "free_licence";
/// `civic.person_media.rights_class` of an official photo with no reuse licence.
pub const OFFICIAL: &str = "official_all_rights_reserved";
/// The `licence` of an official photo: no licence, all rights reserved.
pub const ALL_RIGHTS_RESERVED: &str = "All-rights-reserved";

/// How an official Parliament photo is recorded.
pub mod parliament {
    /// `publisher` of the stored row.
    pub const PUBLISHER: &str = "Parliament of Sri Lanka (parliament.lk)";
    /// `artist`: the photographer is not named; the publisher is.
    pub const ARTIST: &str = "Parliament of Sri Lanka";
    /// `credit`, as the site prints it.
    pub const CREDIT: &str = "Photo: Parliament of Sri Lanka";
    pub const RIGHTS: &str =
        "© Parliament of Sri Lanka, all rights reserved; no reuse licence stated";
    pub const BASIS: &str = "Official portrait of a public office holder, published by the Parliament of Sri Lanka; used by the project owner's decision";
    const HOST: &str = "https://www.parliament.lk";

    /// The member's page on parliament.lk (the source page and the credit link).
    #[must_use]
    pub fn page_url(id: u32) -> String {
        format!("{HOST}/en/members-of-parliament/mp-profile/{id}")
    }

    /// The photo, as most members have it. The "thumbs" file is the largest
    /// the site publishes: the member page shows the same file, and there is
    /// no larger one. Some members' files end in `.JPG`, `.jpeg` or `.gif`
    /// instead ([`photo_in_page`]).
    #[must_use]
    pub fn photo_url(id: u32) -> String {
        format!("{HOST}/uploads/images/members/profile_images/thumbs/{id}.jpg")
    }

    /// The URL of member `id`'s photo as their page (or the directory) prints it.
    #[must_use]
    pub fn photo_in_page(html: &str, id: u32) -> Option<String> {
        let needle = format!("/uploads/images/members/profile_images/thumbs/{id}.");
        let at = html.find(&needle)?;
        let ext: String = html[at + needle.len()..]
            .chars()
            .take_while(char::is_ascii_alphanumeric)
            .collect();
        let ok = matches!(
            ext.to_ascii_lowercase().as_str(),
            "jpg" | "jpeg" | "png" | "gif" | "webp"
        );
        ok.then(|| format!("{HOST}{needle}{ext}"))
    }
}

const API: &str = "https://commons.wikimedia.org/w/api.php";
/// The biggest original taken (some Commons files are tens of megapixels).
const MAX_BYTES: u64 = 40 * 1024 * 1024;

/// A licence the allow-list accepts, in the store's spelling.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Licence {
    /// `PD`, `CC0`, `CC-BY-4.0`, `CC-BY-SA-2.0`, `GODL-India`.
    pub id: String,
    pub url: String,
}

static CC_VERSION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^cc[- ]by(?:[- ]sa)?[- ](\d(?:\.\d)?)(?:[- ].*)?$").expect("regex")
});
static TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<[^>]*>").expect("regex"));
static ISO_DATE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(\d{4})-(\d{2})-(\d{2})").expect("regex"));

/// Text of an HTML fragment: tags dropped, common entities decoded, spaces collapsed.
#[must_use]
pub fn plain(html: &str) -> String {
    let s = TAG.replace_all(html, " ");
    let s = s
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&nbsp;", " ");
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The allow-list. `short` is `LicenseShortName` of the Commons metadata,
/// `url` its `LicenseUrl`. Returns the licence, or why the file is refused.
pub fn classify(short: &str, url: Option<&str>, non_free: bool) -> Result<Licence, String> {
    if non_free {
        return Err("marked non-free on Commons (fair use)".to_owned());
    }
    let s = short.trim();
    if s.is_empty() {
        return Err("no licence stated".to_owned());
    }
    let lower = s.to_lowercase();
    let words: Vec<&str> = lower
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    if words.iter().any(|w| matches!(*w, "nc" | "nd")) {
        return Err(format!("{s}: non-commercial or no-derivatives"));
    }
    let given = |default: &str| url.filter(|u| !u.is_empty()).unwrap_or(default).to_owned();
    if matches!(lower.as_str(), "public domain" | "pd" | "cc-pd" | "pdm")
        || lower.starts_with("pd-")
        || lower.starts_with("pd ")
        || lower.starts_with("public domain")
    {
        return Ok(Licence {
            id: "PD".to_owned(),
            url: given("https://creativecommons.org/publicdomain/mark/1.0/"),
        });
    }
    if words.first() == Some(&"cc0") {
        return Ok(Licence {
            id: "CC0".to_owned(),
            url: given("https://creativecommons.org/publicdomain/zero/1.0/"),
        });
    }
    if lower.starts_with("godl") {
        return Ok(Licence {
            id: "GODL-India".to_owned(),
            url: given("https://data.gov.in/sites/default/files/Gazette_Notification_OGDL.pdf"),
        });
    }
    if let Some(c) = CC_VERSION.captures(s) {
        let v = &c[1];
        let sa = words.contains(&"sa");
        return Ok(if sa {
            Licence {
                id: format!("CC-BY-SA-{v}"),
                url: given(&format!("https://creativecommons.org/licenses/by-sa/{v}/")),
            }
        } else {
            Licence {
                id: format!("CC-BY-{v}"),
                url: given(&format!("https://creativecommons.org/licenses/by/{v}/")),
            }
        });
    }
    Err(format!("{s}: not on the allow-list"))
}

/// Where the default square sits in a portrait-shaped photo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Framing {
    /// At the top (a Commons photo: the head is near the top of a tall shot).
    Top,
    /// The whole photo, centred on a square of its height whose sides are
    /// filled with the photo's own background (a passport-style official
    /// photo: the face fills the frame, and a cut square would lose the hair
    /// or the chin; the whole photo gives the head and shoulders the Commons
    /// portraits have). The circle the site draws hides the filled corners.
    Contain,
}

/// The square to keep, `[x, y, side, side]`: the pinned one, else the largest
/// square at the top centre of a portrait-shaped photo (heads are near the
/// top) or at the centre of a landscape one.
pub fn square(w: u32, h: u32, pin: Option<[u32; 4]>) -> Result<[u32; 4]> {
    square_framed(w, h, pin, Framing::Top)
}

/// [`square`] with the framing of a portrait-shaped photo chosen.
pub fn square_framed(w: u32, h: u32, pin: Option<[u32; 4]>, framing: Framing) -> Result<[u32; 4]> {
    if let Some([x, y, cw, ch]) = pin {
        if cw != ch || cw == 0 {
            bail!("crop {cw}x{ch} is not a square");
        }
        if x + cw > w || y + ch > h {
            bail!("crop [{x},{y},{cw},{ch}] falls outside the {w}x{h} photo");
        }
        return Ok(pin.unwrap_or_default());
    }
    let side = w.min(h);
    Ok(if h > w {
        let y = match framing {
            Framing::Top | Framing::Contain => 0,
        };
        [0, y, side, side]
    } else {
        [(w - side) / 2, (h - side) / 2, side, side]
    })
}

/// What the metadata of one Commons file says.
#[derive(Debug, Clone)]
pub struct CommonsFile {
    pub page_url: String,
    pub original_url: String,
    pub width: u32,
    pub height: u32,
    pub licence: Result<Licence, String>,
    pub artist: String,
    pub credit: Option<String>,
    pub taken_on: Option<NaiveDate>,
}

fn meta_value(m: &serde_json::Value, key: &str) -> String {
    m.get(key)
        .and_then(|v| v.get("value"))
        .and_then(|v| v.as_str())
        .map(plain)
        .unwrap_or_default()
}

/// Reads a file's description from the Commons API response (pure).
pub fn parse_imageinfo(v: &serde_json::Value, file: &str) -> Result<CommonsFile> {
    let page = v
        .get("query")
        .and_then(|q| q.get("pages"))
        .and_then(|p| p.as_object())
        .and_then(|p| p.values().next())
        .with_context(|| format!("Commons returned no page for {file}"))?;
    let ii = page
        .get("imageinfo")
        .and_then(|i| i.get(0))
        .with_context(|| format!("Commons has no file {file}"))?;
    let m = ii.get("extmetadata").cloned().unwrap_or_default();
    let short = meta_value(&m, "LicenseShortName");
    let lic_url = meta_value(&m, "LicenseUrl");
    let non_free = meta_value(&m, "NonFree").eq_ignore_ascii_case("true");
    let artist: String = meta_value(&m, "Artist").chars().take(200).collect();
    let mut licence = classify(&short, Some(&lic_url), non_free);
    if licence.is_ok() && artist.is_empty() {
        licence = Err("no artist stated".to_owned());
    }
    let credit = Some(meta_value(&m, "Credit"))
        .filter(|c| !c.is_empty())
        .map(|c| c.chars().take(300).collect());
    let taken_on = ISO_DATE
        .captures(&meta_value(&m, "DateTimeOriginal"))
        .and_then(|c| {
            NaiveDate::from_ymd_opt(c[1].parse().ok()?, c[2].parse().ok()?, c[3].parse().ok()?)
        });
    let num = |k: &str| ii.get(k).and_then(serde_json::Value::as_u64).unwrap_or(0);
    Ok(CommonsFile {
        page_url: ii
            .get("descriptionurl")
            .and_then(|u| u.as_str())
            .context("no descriptionurl")?
            .to_owned(),
        original_url: ii
            .get("url")
            .and_then(|u| u.as_str())
            .context("no url")?
            .to_owned(),
        width: u32::try_from(num("width")).unwrap_or(0),
        height: u32::try_from(num("height")).unwrap_or(0),
        licence,
        artist,
        credit,
        taken_on,
    })
}

/// The derivatives of one photo.
pub struct Derived {
    /// `(size, WebP bytes)` per entry of [`SIZES`].
    pub webp: Vec<(u32, Vec<u8>)>,
    /// Pixels of the decoded original.
    pub original: (u32, u32),
    /// Side of the square kept, in pixels of the original.
    pub side: u32,
}

/// Cuts the square, scales it to each of [`SIZES`] and encodes lossless WebP
/// (the pure-Rust encoder has no lossy mode; a 256 px portrait is about
/// 100 KB). Returns `(size, bytes)` pairs and the decoded size of the original.
pub fn derive(original: &[u8], pin: Option<[u32; 4]>) -> Result<Derived> {
    derive_framed(original, pin, Framing::Top)
}

/// [`derive`] with the default framing chosen.
pub fn derive_framed(original: &[u8], pin: Option<[u32; 4]>, framing: Framing) -> Result<Derived> {
    let reader = ImageReader::new(Cursor::new(original)).with_guessed_format()?;
    let mut decoder = reader.into_decoder().context("not a readable image")?;
    let orientation = decoder.orientation()?;
    let mut img = DynamicImage::from_decoder(decoder).context("decoding the image")?;
    img.apply_orientation(orientation);
    let (w, h) = (img.width(), img.height());
    let (cropped, side) = if framing == Framing::Contain && pin.is_none() && h > w {
        (contain(&img), h)
    } else {
        let [x, y, side, _] = square_framed(w, h, pin, framing)?;
        (img.crop_imm(x, y, side, side), side)
    };
    let mut out = Vec::new();
    for size in SIZES {
        let scaled = cropped
            .resize_exact(size, size, FilterType::Lanczos3)
            .to_rgb8();
        let mut buf = Vec::new();
        image::codecs::webp::WebPEncoder::new_lossless(&mut buf)
            .write_image(scaled.as_raw(), size, size, image::ExtendedColorType::Rgb8)
            .context("encoding WebP")?;
        out.push((size, buf));
    }
    Ok(Derived {
        webp: out,
        original: (w, h),
        side,
    })
}

/// The background of a photo: the mean of a few pixels in its two top corners.
fn background(img: &image::RgbImage) -> image::Rgb<u8> {
    let (w, h) = img.dimensions();
    let n = 4.min(w).min(h);
    let mut sum = [0u32; 3];
    let mut count = 0u32;
    for y in 0..n {
        for x in (0..n).chain(w.saturating_sub(n)..w) {
            let p = img.get_pixel(x, y);
            for c in 0..3 {
                sum[c] += u32::from(p[c]);
            }
            count += 1;
        }
    }
    let avg = |c: usize| u8::try_from(sum[c] / count.max(1)).unwrap_or(255);
    image::Rgb([avg(0), avg(1), avg(2)])
}

/// A tall photo, whole, centred on a square of its height ([`Framing::Contain`]).
fn contain(img: &DynamicImage) -> DynamicImage {
    let rgb = img.to_rgb8();
    let (w, h) = rgb.dimensions();
    let mut canvas = image::RgbImage::from_pixel(h, h, background(&rgb));
    image::imageops::replace(&mut canvas, &rgb, i64::from((h - w) / 2), 0);
    DynamicImage::ImageRgb8(canvas)
}

/// What one person's fetch came to.
#[derive(Debug, Serialize)]
pub struct PortraitOutcome {
    pub person_key: String,
    /// `stored` | `rejected` | `skipped` | `withdrawn` | `no-person` | `failed`
    pub result: String,
    pub detail: String,
}

/// Quotes a Commons file name for a `titles=` parameter.
fn title(file: &str) -> String {
    format!("File:{}", file.replace('_', " "))
}

async fn api_get(client: &reqwest::Client, file: &str) -> Result<serde_json::Value> {
    for attempt in 1..=6u32 {
        let url = reqwest::Url::parse_with_params(
            API,
            [
                ("action", "query"),
                ("format", "json"),
                ("prop", "imageinfo"),
                ("iiprop", "url|size|mime|extmetadata"),
                ("redirects", "1"),
                ("titles", title(file).as_str()),
            ],
        )?;
        let res = client.get(url).send().await?;
        if res.status() == reqwest::StatusCode::TOO_MANY_REQUESTS || res.status().is_server_error()
        {
            // the API asks to slow down: honest backoff (Retry-After, else 5 s steps)
            let wait = res
                .headers()
                .get(reqwest::header::RETRY_AFTER)
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.parse::<u64>().ok())
                .unwrap_or(5 * u64::from(attempt))
                .min(60);
            tracing::warn!(file, attempt, wait, status = %res.status(), "Commons asks to slow down");
            tokio::time::sleep(Duration::from_secs(wait)).await;
            continue;
        }
        return Ok(res.error_for_status()?.json().await?);
    }
    bail!("Commons kept refusing the request for {file}")
}

async fn download(client: &reqwest::Client, url: &str) -> Result<Bytes> {
    for attempt in 1..=6u32 {
        let res = client.get(url).send().await?;
        if res.status() == reqwest::StatusCode::TOO_MANY_REQUESTS || res.status().is_server_error()
        {
            let wait = res
                .headers()
                .get(reqwest::header::RETRY_AFTER)
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.parse::<u64>().ok())
                .unwrap_or(5 * u64::from(attempt))
                .min(60);
            tokio::time::sleep(Duration::from_secs(wait)).await;
            continue;
        }
        let res = res.error_for_status()?;
        if res.content_length().is_some_and(|l| l > MAX_BYTES) {
            bail!("{url} is larger than {MAX_BYTES} bytes");
        }
        let b = res.bytes().await?;
        if b.len() as u64 > MAX_BYTES {
            bail!("{url} is larger than {MAX_BYTES} bytes");
        }
        return Ok(b);
    }
    bail!("the server kept refusing {url}")
}

/// One portrait row, whatever its rights class (the table's check refuses a
/// row whose licence does not fit its class).
const UPSERT: &str = "INSERT INTO civic.person_media
       (person_key, role, sha256, derivatives, width, height, source_url, licence, licence_url,
        artist, credit, taken_on, crop, verified_at,
        rights_class, publisher, original_url, rights_statement, rights_basis)
     VALUES ($1, 'portrait', $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, now(), $13, $14, $15, $16, $17)
     ON CONFLICT (person_key, role) DO UPDATE SET
        sha256 = EXCLUDED.sha256, derivatives = EXCLUDED.derivatives, width = EXCLUDED.width,
        height = EXCLUDED.height, source_url = EXCLUDED.source_url, licence = EXCLUDED.licence,
        licence_url = EXCLUDED.licence_url, artist = EXCLUDED.artist, credit = EXCLUDED.credit,
        taken_on = EXCLUDED.taken_on, crop = EXCLUDED.crop, verified_at = EXCLUDED.verified_at,
        rights_class = EXCLUDED.rights_class, publisher = EXCLUDED.publisher,
        original_url = EXCLUDED.original_url, rights_statement = EXCLUDED.rights_statement,
        rights_basis = EXCLUDED.rights_basis";

/// Writes the registry's `official_portraits` into `civic.media_switches`.
/// Fast (no network): this is how every official photo is withdrawn or
/// shown again. Nothing is deleted either way. Returns whether they are shown.
pub async fn apply_switch(pool: &PgPool, reg: &Registry) -> Result<bool> {
    let shown = reg.official_portraits.shown();
    sqlx::query(
        "INSERT INTO civic.media_switches (rights_class, shown, set_at, note)
         VALUES ($1, $2, now(), $3)
         ON CONFLICT (rights_class) DO UPDATE SET
           shown = EXCLUDED.shown, note = EXCLUDED.note,
           set_at = CASE WHEN civic.media_switches.shown = EXCLUDED.shown
                         THEN civic.media_switches.set_at ELSE now() END",
    )
    .bind(OFFICIAL)
    .bind(shown)
    .bind("official_portraits in registry/civic/portraits.yaml")
    .execute(pool)
    .await?;
    Ok(shown)
}

/// Downloads an official photo, refusing anything that is not an image from
/// parliament.lk (a redirect to an error page, say).
async fn download_official(client: &reqwest::Client, url: &str) -> Result<Bytes> {
    let res = client.get(url).send().await?.error_for_status()?;
    if res.url().host_str() != Some("www.parliament.lk") {
        bail!("{url} redirected to {}", res.url());
    }
    let ct = res
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    if !ct.starts_with("image/") {
        bail!("{url} is {ct:?}, not an image");
    }
    let b = res.bytes().await?;
    if b.len() as u64 > MAX_BYTES {
        bail!("{url} is larger than {MAX_BYTES} bytes");
    }
    Ok(b)
}

/// The member's photo and where it came from. The file is
/// `thumbs/{id}.jpg` for most members, but some are `.JPG`, `.jpeg` or `.gif`:
/// when `.jpg` is not there, the member's page names the file.
async fn download_member_photo(client: &reqwest::Client, id: u32) -> Result<(Bytes, String)> {
    let first = parliament::photo_url(id);
    match download_official(client, &first).await {
        Ok(b) => return Ok((b, first)),
        Err(e) if !e.to_string().contains("404") => return Err(e),
        Err(_) => {}
    }
    let html = client
        .get(parliament::page_url(id))
        .send()
        .await?
        .error_for_status()?
        .text()
        .await?;
    let url = parliament::photo_in_page(&html, id)
        .with_context(|| format!("no photo of member {id} on their parliament.lk page"))?;
    tokio::time::sleep(Duration::from_millis(500)).await;
    Ok((download_official(client, &url).await?, url))
}

async fn one_official(
    pool: &PgPool,
    store: &dyn BlobStore,
    client: &reqwest::Client,
    def: &PortraitDef,
    id: u32,
    refresh: bool,
) -> Result<PortraitOutcome> {
    let key = def.person_key.clone();
    let page = parliament::page_url(id);
    // the original already stored for this member is cut again, not downloaded again
    let held: Option<(String, Option<String>)> = sqlx::query_as(
        "SELECT sha256, original_url FROM civic.person_media
         WHERE person_key = $1 AND role = 'portrait' AND source_url = $2 AND rights_class = $3",
    )
    .bind(&key)
    .bind(&page)
    .bind(OFFICIAL)
    .fetch_optional(pool)
    .await?;
    let stored = match &held {
        Some((sha, Some(url))) if !refresh => store
            .get(&crate::docs::files::blob_ref(sha, 0)?)
            .await
            .ok()
            .map(|b| (b, url.clone())),
        _ => None,
    };
    let reused = stored.is_some();
    let (original, url) = match stored {
        Some(s) => s,
        None => {
            let s = download_member_photo(client, id).await?;
            // sequential and unhurried: one member at a time
            tokio::time::sleep(Duration::from_millis(500)).await;
            s
        }
    };
    let Derived {
        webp: derived,
        original: (w, h),
        side,
    } = derive_framed(&original, def.crop, Framing::Contain)?;
    let (orig_ref, _) = store.put_cas(Ns::Raw, original).await?;
    let mut shas = serde_json::Map::new();
    for (size, bytes) in derived {
        let (r, _) = store.put_cas(Ns::Raw, Bytes::from(bytes)).await?;
        shas.insert(size.to_string(), serde_json::Value::String(r.hex()));
    }
    let pin = def
        .crop
        .map(|[x, y, cw, ch]| serde_json::json!([x, y, cw, ch]));
    sqlx::query(UPSERT)
        .bind(&key)
        .bind(orig_ref.hex())
        .bind(sqlx::types::Json(serde_json::Value::Object(shas)))
        .bind(i32::try_from(w)?)
        .bind(i32::try_from(h)?)
        .bind(&page)
        .bind(ALL_RIGHTS_RESERVED)
        .bind(None::<&str>)
        .bind(parliament::ARTIST)
        .bind(parliament::CREDIT)
        .bind(None::<NaiveDate>)
        .bind(pin.map(sqlx::types::Json))
        .bind(OFFICIAL)
        .bind(parliament::PUBLISHER)
        .bind(&url)
        .bind(parliament::RIGHTS)
        .bind(parliament::BASIS)
        .execute(pool)
        .await?;
    let low = if side < SIZES[1] {
        format!(" (low resolution: the square is {side} px, scaled up)")
    } else {
        String::new()
    };
    Ok(PortraitOutcome {
        person_key: key,
        result: "stored".to_owned(),
        detail: format!(
            "parliament.lk member {id}: {ALL_RIGHTS_RESERVED}, {}{}{low}",
            parliament::ARTIST,
            if reused {
                " (stored original re-cut)"
            } else {
                ""
            }
        ),
    })
}

async fn one(
    pool: &PgPool,
    store: &dyn BlobStore,
    client: &reqwest::Client,
    def: &PortraitDef,
    file: &str,
) -> Result<PortraitOutcome> {
    let key = def.person_key.clone();
    let info = parse_imageinfo(&api_get(client, file).await?, file)?;
    let licence = match &info.licence {
        Ok(l) => l.clone(),
        Err(why) => {
            sqlx::query(
                "DELETE FROM civic.person_media WHERE person_key = $1 AND role = 'portrait'",
            )
            .bind(&key)
            .execute(pool)
            .await?;
            return Ok(PortraitOutcome {
                person_key: key,
                result: "rejected".to_owned(),
                detail: format!("{file}: {why}"),
            });
        }
    };
    let original = download(client, &info.original_url).await?;
    let Derived {
        webp: derived,
        original: (w, h),
        side,
    } = derive(&original, def.crop)?;
    let (orig_ref, _) = store.put_cas(Ns::Raw, original).await?;
    let mut shas = serde_json::Map::new();
    for (size, bytes) in derived {
        let (r, _) = store.put_cas(Ns::Raw, Bytes::from(bytes)).await?;
        shas.insert(size.to_string(), serde_json::Value::String(r.hex()));
    }
    let pin = def
        .crop
        .map(|[x, y, cw, ch]| serde_json::json!([x, y, cw, ch]));
    sqlx::query(UPSERT)
        .bind(&key)
        .bind(orig_ref.hex())
        .bind(sqlx::types::Json(serde_json::Value::Object(shas)))
        .bind(i32::try_from(w)?)
        .bind(i32::try_from(h)?)
        .bind(&info.page_url)
        .bind(&licence.id)
        .bind(&licence.url)
        .bind(&info.artist)
        .bind(&info.credit)
        .bind(info.taken_on)
        .bind(pin.map(sqlx::types::Json))
        .bind(FREE_LICENCE)
        .bind(None::<&str>)
        .bind(&info.original_url)
        .bind(None::<&str>)
        .bind(None::<&str>)
        .execute(pool)
        .await?;
    let low = if side < SIZES[1] {
        format!(" (low resolution: the square is {side} px, scaled up)")
    } else {
        String::new()
    };
    Ok(PortraitOutcome {
        person_key: key,
        result: "stored".to_owned(),
        detail: format!("{file}: {} by {}{low}", licence.id, info.artist),
    })
}

/// [`PortraitOutcome::result`] of a pin whose person the database does not
/// hold (yet): nothing is downloaded, as `civic.person_media` could not take
/// the row. Usual after a restore from an older snapshot, whose persons
/// predate `portraits.yaml`; the next fetch after the person arrives stores it.
pub const NO_PERSON: &str = "no-person";

/// SQLSTATE `foreign_key_violation`.
fn is_missing_person(e: &anyhow::Error) -> bool {
    e.chain().any(|c| {
        c.downcast_ref::<sqlx::Error>()
            .and_then(|e| e.as_database_error())
            .is_some_and(|d| d.code().as_deref() == Some("23503"))
    })
}

fn failed(def: &PortraitDef, what: String, e: &anyhow::Error) -> PortraitOutcome {
    let missing = is_missing_person(e);
    PortraitOutcome {
        person_key: def.person_key.clone(),
        result: if missing { NO_PERSON } else { "failed" }.to_owned(),
        detail: if missing {
            format!("{what}: no person {} in civic.persons", def.person_key)
        } else {
            format!("{what}: {e:#}")
        },
    }
}

/// Fetches the pinned portraits (all, or only `only`). A failure of one does
/// not stop the others. Applies the official switch first; while official
/// photos are withdrawn none is downloaded, and the stored ones are kept.
/// `refresh` downloads an official photo again even when its original is held.
/// A pin whose person is not in `civic.persons` comes out as [`NO_PERSON`],
/// without a download.
pub async fn fetch(
    pool: &PgPool,
    store: &dyn BlobStore,
    reg: &Registry,
    only: Option<&str>,
    refresh: bool,
) -> Result<Vec<PortraitOutcome>> {
    let official_shown = apply_switch(pool, reg).await?;
    let client = reqwest::Client::builder()
        .user_agent(crate::http::USER_AGENT)
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(120))
        .build()?;
    let keys: Vec<&str> = reg
        .portraits
        .iter()
        .map(|d| d.person_key.as_str())
        .collect();
    let held: std::collections::HashSet<String> =
        sqlx::query_scalar("SELECT person_key FROM civic.persons WHERE person_key = ANY($1)")
            .bind(&keys)
            .fetch_all(pool)
            .await?
            .into_iter()
            .collect();
    let no_person = |def: &PortraitDef, what: String| PortraitOutcome {
        person_key: def.person_key.clone(),
        result: NO_PERSON.to_owned(),
        detail: format!("{what}: no person {} in civic.persons", def.person_key),
    };
    let mut out = Vec::new();
    for def in &reg.portraits {
        if only.is_some_and(|k| k != def.person_key) {
            continue;
        }
        if let Some(id) = def.parliament_member_id {
            if !official_shown {
                out.push(PortraitOutcome {
                    person_key: def.person_key.clone(),
                    result: "withdrawn".to_owned(),
                    detail: format!(
                        "parliament.lk member {id}: official_portraits is withdrawn; not fetched, nothing deleted"
                    ),
                });
                continue;
            }
            let what = format!("parliament.lk member {id}");
            if !held.contains(&def.person_key) {
                out.push(no_person(def, what));
                continue;
            }
            out.push(
                match one_official(pool, store, &client, def, id, refresh).await {
                    Ok(o) => o,
                    Err(e) => failed(def, what, &e),
                },
            );
            continue;
        }
        let Some(file) = def.commons_file.as_deref() else {
            out.push(PortraitOutcome {
                person_key: def.person_key.clone(),
                result: "skipped".to_owned(),
                detail: def.skip.clone().unwrap_or_default(),
            });
            continue;
        };
        if !held.contains(&def.person_key) {
            out.push(no_person(def, file.to_owned()));
            continue;
        }
        out.push(match one(pool, store, &client, def, file).await {
            Ok(o) => o,
            Err(e) => failed(def, file.to_owned(), &e),
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(short: &str) -> String {
        classify(short, None, false).expect(short).id
    }

    #[test]
    fn the_allow_list_accepts_free_licences() {
        assert_eq!(ok("Public domain"), "PD");
        assert_eq!(ok("PD-USGov-Military"), "PD");
        assert_eq!(ok("CC0"), "CC0");
        assert_eq!(ok("CC BY 4.0"), "CC-BY-4.0");
        assert_eq!(ok("CC BY 2.0"), "CC-BY-2.0");
        assert_eq!(ok("CC BY-SA 4.0"), "CC-BY-SA-4.0");
        assert_eq!(ok("CC BY-SA 2.0"), "CC-BY-SA-2.0");
        assert_eq!(ok("cc-by-sa-3.0"), "CC-BY-SA-3.0");
        assert_eq!(ok("GODL-India"), "GODL-India");
    }

    #[test]
    fn the_allow_list_refuses_everything_else() {
        for bad in [
            "CC BY-NC 4.0",
            "CC BY-NC-SA 3.0",
            "CC BY-ND 2.0",
            "CC BY-NC-ND 4.0",
            "Attribution",
            "OGL 3",
            "Fair use",
            "All rights reserved",
            "",
        ] {
            assert!(
                classify(bad, None, false).is_err(),
                "{bad:?} must be refused"
            );
        }
        assert!(
            classify("CC BY 4.0", None, true).is_err(),
            "non-free flag wins"
        );
    }

    #[test]
    fn licence_urls_are_kept_or_filled() {
        let l = classify(
            "CC BY 4.0",
            Some("https://creativecommons.org/licenses/by/4.0"),
            false,
        )
        .expect("licence");
        assert_eq!(l.url, "https://creativecommons.org/licenses/by/4.0");
        let l = classify("CC BY-SA 3.0", None, false).expect("licence");
        assert_eq!(l.url, "https://creativecommons.org/licenses/by-sa/3.0/");
    }

    #[test]
    fn official_photos_are_kept_whole_on_their_own_background() {
        // a 30x40 photo: white background, a dark "face" in the middle
        let img = image::RgbImage::from_fn(30, 40, |x, y| {
            if (8..22).contains(&x) && (5..35).contains(&y) {
                image::Rgb([20, 20, 20])
            } else {
                image::Rgb([250, 250, 250])
            }
        });
        let mut png = Vec::new();
        image::DynamicImage::ImageRgb8(img)
            .write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
            .expect("png");
        let d = derive_framed(&png, None, Framing::Contain).expect("derive");
        assert_eq!((d.original, d.side), ((30, 40), 40));
        let big = image::load_from_memory(&d.webp[1].1)
            .expect("decodes")
            .to_rgb8();
        assert_eq!(big.dimensions(), (256, 256));
        // the added sides are the background, the middle is the photo
        assert!(big.get_pixel(3, 128)[0] > 240, "left fill");
        assert!(big.get_pixel(252, 128)[0] > 240, "right fill");
        assert!(big.get_pixel(128, 128)[0] < 40, "the face");
        // a pin still cuts the square it names
        let d = derive_framed(&png, Some([0, 5, 30, 30]), Framing::Contain).expect("derive");
        assert_eq!(d.side, 30);
        // Commons photos keep the top square
        assert_eq!(
            square_framed(300, 364, None, Framing::Top).expect("sq"),
            [0, 0, 300, 300]
        );
    }

    #[test]
    fn official_photos_are_labelled_all_rights_reserved() {
        assert_eq!(
            parliament::photo_url(3560),
            "https://www.parliament.lk/uploads/images/members/profile_images/thumbs/3560.jpg"
        );
        assert_eq!(
            parliament::page_url(3560),
            "https://www.parliament.lk/en/members-of-parliament/mp-profile/3560"
        );
        assert_eq!(
            parliament::photo_in_page(
                "<img src='https://www.parliament.lk/uploads/images/members/profile_images/thumbs/3473.JPG' class='x'>",
                3473
            )
            .as_deref(),
            Some("https://www.parliament.lk/uploads/images/members/profile_images/thumbs/3473.JPG")
        );
        assert_eq!(
            parliament::photo_in_page(
                "/uploads/images/members/profile_images/thumbs/3473.exe",
                3473
            ),
            None,
            "only image files"
        );
        assert_eq!(parliament::photo_in_page("thumbs/3474.jpg", 3473), None);
        assert_eq!(ALL_RIGHTS_RESERVED, "All-rights-reserved");
        assert!(parliament::RIGHTS.contains("all rights reserved"));
        assert!(parliament::RIGHTS.contains("no reuse licence"));
        // the all-rights-reserved label is never a licence the Commons allow-list takes
        assert!(classify(ALL_RIGHTS_RESERVED, None, false).is_err());
        assert!(classify(parliament::RIGHTS, None, false).is_err());
        for free in ["PD", "CC0", "CC-BY-4.0"] {
            assert_ne!(free, ALL_RIGHTS_RESERVED);
        }
    }

    #[test]
    fn crops_are_square_and_inside_the_photo() {
        assert_eq!(square(500, 800, None).expect("sq"), [0, 0, 500, 500]);
        assert_eq!(square(800, 500, None).expect("sq"), [150, 0, 500, 500]);
        assert_eq!(
            square(800, 500, Some([10, 20, 300, 300])).expect("sq"),
            [10, 20, 300, 300]
        );
        assert!(square(800, 500, Some([600, 0, 300, 300])).is_err());
        assert!(square(800, 500, Some([0, 0, 300, 200])).is_err());
    }

    fn info(artist: &str, short: &str, non_free: &str) -> serde_json::Value {
        serde_json::json!({"query": {"pages": {"1": {"imageinfo": [{
        "url": "https://upload.wikimedia.org/x.jpg",
        "descriptionurl": "https://commons.wikimedia.org/wiki/File:X.jpg",
        "width": 700, "height": 900,
        "extmetadata": {
            "LicenseShortName": {"value": short},
            "LicenseUrl": {"value": "https://creativecommons.org/licenses/by-sa/2.0"},
            "Artist": {"value": artist},
            "Credit": {"value": "<a href=\"x\">Own work</a>"},
            "DateTimeOriginal": {"value": "2009-07-03 10:00:00"},
            "NonFree": {"value": non_free}
        }}]}}}})
    }

    #[test]
    fn commons_metadata_is_read_with_html_stripped() {
        let f = parse_imageinfo(
            &info("<a href=\"u\">Rajith &amp; Co</a>", "CC BY-SA 2.0", ""),
            "X.jpg",
        )
        .expect("info");
        assert_eq!(f.artist, "Rajith & Co");
        assert_eq!(f.licence.expect("licence").id, "CC-BY-SA-2.0");
        assert_eq!(f.credit.as_deref(), Some("Own work"));
        assert_eq!(f.taken_on, NaiveDate::from_ymd_opt(2009, 7, 3));
        assert_eq!((f.width, f.height), (700, 900));
    }

    #[test]
    fn a_missing_artist_or_non_free_flag_refuses_the_file() {
        let f = parse_imageinfo(&info("", "CC BY 4.0", ""), "X.jpg").expect("info");
        assert_eq!(f.licence, Err("no artist stated".to_owned()));
        let f = parse_imageinfo(&info("A", "CC BY 4.0", "true"), "X.jpg").expect("info");
        assert!(f.licence.is_err());
    }

    #[test]
    fn derivatives_are_square_webp() {
        // a 40x60 gradient PNG, encoded in memory
        let img =
            image::RgbImage::from_fn(40, 60, |x, y| image::Rgb([x as u8 * 6, y as u8 * 4, 90]));
        let mut png = Vec::new();
        image::DynamicImage::ImageRgb8(img)
            .write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
            .expect("png");
        let Derived {
            webp: out,
            original: (w, h),
            side,
        } = derive(&png, None).expect("derive");
        assert_eq!((w, h, side), (40, 60, 40));
        assert_eq!(out.iter().map(|(s, _)| *s).collect::<Vec<_>>(), [96, 256]);
        for (size, bytes) in out {
            assert_eq!(&bytes[..4], b"RIFF");
            assert_eq!(&bytes[8..12], b"WEBP");
            let d = image::load_from_memory(&bytes).expect("decodes");
            assert_eq!((d.width(), d.height()), (size, size));
        }
        assert!(derive(b"not an image", None).is_err());
    }
}
