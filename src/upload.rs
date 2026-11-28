//! Uploading files to a server. Uploaders use ShareX's custom uploader format
//! (`.sxcu`, JSON), so anything ShareX can upload to works here too: put the
//! file into `%APPDATA%\Snapy\uploaders`. catbox.moe is built in.

use std::collections::BTreeMap;
use std::hash::{BuildHasher, Hasher};
use std::path::{Path, PathBuf};
use std::io::{Read, Cursor};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail, ensure};
use serde::Deserialize;
use ureq::ResponseExt;
use crate::lang::t;

/// pomf.lain.la: anonymous, a direct link to the file (pictures embed in
/// chats). catbox.moe refused anonymous uploads from the user's network
/// (412 "Invalid uploader", 2026-11-28), so it is no longer the default.
pub const DEFAULT_UPLOADER: &str = "pomf.lain.la";

/// One uploader: the fields of a ShareX `.sxcu` file that Snapy understands.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Uploader {
    pub name: String,
    pub request_method: String,
    #[serde(rename = "RequestURL")]
    pub request_url: String,
    /// Query string.
    pub parameters: BTreeMap<String, String>,
    pub headers: BTreeMap<String, String>,
    /// `MultipartFormData` (default), `FormURLEncoded`, `JSON`, `XML`, `Binary` or `None`.
    pub body: String,
    /// Form fields sent next to the file.
    pub arguments: BTreeMap<String, String>,
    /// Body template for `JSON` / `XML`.
    pub data: String,
    pub file_form_name: String,
    /// Template for the link, e.g. `{json:data.link}`; empty means the whole response.
    #[serde(rename = "URL")]
    pub url: String,
    #[serde(rename = "DeletionURL")]
    pub deletion_url: String,
    pub error_message: String,
}

pub struct Uploaded {
    pub url: String,
    pub deletion_url: Option<String>,
}

fn catbox() -> Uploader {
    Uploader {
        name: "catbox.moe".into(),
        request_method: "POST".into(),
        request_url: "https://catbox.moe/user/api.php".into(),
        body: "MultipartFormData".into(),
        arguments: [("reqtype".to_string(), "fileupload".to_string())].into(),
        file_form_name: "fileToUpload".into(),
        url: "{response}".into(),
        ..Uploader::default()
    }
}

/// A pomf-style host: `files[]` in a multipart form, JSON back.
fn pomf(name: &str, url: &str) -> Uploader {
    Uploader {
        name: name.into(),
        request_method: "POST".into(),
        request_url: url.into(),
        body: "MultipartFormData".into(),
        file_form_name: "files[]".into(),
        url: "{json:files[0].url}".into(),
        ..Uploader::default()
    }
}

/// tmpfiles.org: anonymous, kept about an hour; links to the file's page.
fn tmpfiles() -> Uploader {
    Uploader {
        name: "tmpfiles.org".into(),
        request_method: "POST".into(),
        request_url: "https://tmpfiles.org/api/v1/upload".into(),
        body: "MultipartFormData".into(),
        file_form_name: "file".into(),
        url: "{json:data.url}".into(),
        ..Uploader::default()
    }
}

/// The built-in hosts, the default first.
fn built_in() -> Vec<Uploader> {
    vec![pomf(DEFAULT_UPLOADER, "https://pomf.lain.la/upload.php"), pomf("qu.ax", "https://qu.ax/upload.php"), tmpfiles(), catbox()]
}

/// Folder with the user's `.sxcu` files.
pub fn dir() -> PathBuf {
    crate::config::config_dir().join("uploaders")
}

pub fn parse(text: &str) -> Result<Uploader> {
    let mut uploader: Uploader = serde_json::from_str(text.trim_start_matches('\u{feff}'))?;
    uploader.name = uploader.name.trim().to_string();
    ensure!(!uploader.request_url.trim().is_empty(), t("В загрузчике нет RequestURL", "The uploader has no RequestURL"));
    Ok(uploader)
}

/// Built-in uploaders first, then the user's files (named after the file when `Name` is empty).
pub fn all() -> Vec<Uploader> {
    let mut list = built_in();
    let Ok(entries) = std::fs::read_dir(dir()) else { return list };
    let mut files: Vec<PathBuf> = entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("sxcu") || e.eq_ignore_ascii_case("json")))
        .collect();
    files.sort();
    for path in files {
        match std::fs::read_to_string(&path).map_err(anyhow::Error::from).and_then(|t| parse(&t)) {
            Ok(mut uploader) => {
                if uploader.name.is_empty() {
                    uploader.name = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                }
                if !list.iter().any(|u| u.name.eq_ignore_ascii_case(&uploader.name)) {
                    list.push(uploader);
                }
            }
            Err(err) => log::warn!("uploader {}: {err:#}", path.display()),
        }
    }
    list
}

pub fn find(name: &str) -> Result<Uploader> {
    all()
        .into_iter()
        .find(|u| u.name.eq_ignore_ascii_case(name.trim()))
        .ok_or_else(|| anyhow!(tr!("Загрузчик «{name}» не найден — положи его .sxcu в {}", "Uploader «{name}» not found — put its .sxcu into {}", dir().display())))
}

// ---------------------------------------------------------------------------- request

struct Response {
    body: String,
    headers: Vec<(String, String)>,
    url: String,
}

struct Ctx<'a> {
    file_name: &'a str,
    response: Option<&'a Response>,
}

pub fn upload(uploader: &Uploader, file_name: &str, bytes: &[u8]) -> Result<Uploaded> {
    upload_reader(uploader, file_name, &mut Cursor::new(bytes), bytes.len() as u64)
}

pub fn upload_file(uploader: &Uploader, file_name: &str, path: &Path) -> Result<Uploaded> {
    let mut file = std::fs::File::open(path)?;
    let size = file.metadata()?.len();
    upload_reader(uploader, file_name, &mut file, size)
}

fn upload_reader(uploader: &Uploader, file_name: &str, input: &mut dyn Read, size: u64) -> Result<Uploaded> {
    let ctx = Ctx { file_name, response: None };
    let mut url = expand(uploader.request_url.trim(), &ctx)?;
    if !uploader.parameters.is_empty() {
        let mut query = Vec::new();
        for (k, v) in &uploader.parameters {
            query.push((k.clone(), expand(v, &ctx)?));
        }
        url.push(if url.contains('?') { '&' } else { '?' });
        url.push_str(&form_encode(&query));
    }
    let method = match uploader.request_method.trim() {
        "" => "POST".to_string(),
        m => m.to_ascii_uppercase(),
    };
    let mut builder = ureq::http::Request::builder().method(method.as_str()).uri(&url);
    let mut has_content_type = false;
    for (k, v) in &uploader.headers {
        has_content_type |= k.eq_ignore_ascii_case("content-type");
        builder = builder.header(k.as_str(), expand(v, &ctx)?);
    }
    let mut arguments = Vec::new();
    for (k, v) in &uploader.arguments {
        arguments.push((k.clone(), expand(v, &ctx)?));
    }
    let (content_type, mut body, length): (Option<String>, Box<dyn Read + '_>, u64) = match uploader.body.trim().to_ascii_lowercase().as_str() {
        "" | "multipartformdata" => {
            let field = if uploader.file_form_name.trim().is_empty() { "file" } else { uploader.file_form_name.trim() };
            let (ct, prefix, suffix) = multipart_parts(&arguments, field, file_name, mime_type(file_name));
            let length = prefix.len() as u64 + size + suffix.len() as u64;
            (Some(ct), Box::new(Cursor::new(prefix).chain(input).chain(Cursor::new(suffix))), length)
        }
        "binary" => (Some(mime_type(file_name).to_string()), Box::new(input), size),
        kind => {
            let (ct, bytes) = match kind {
                "formurlencoded" => (Some("application/x-www-form-urlencoded".to_string()), form_encode(&arguments).into_bytes()),
                "json" => (Some("application/json".to_string()), data_template(&uploader.data, file_name, true).into_bytes()),
                "xml" => (Some("application/xml".to_string()), data_template(&uploader.data, file_name, false).into_bytes()),
                "none" => (None, Vec::new()),
                other => bail!(tr!("Тело запроса «{other}» не поддерживается", "Request body «{other}» is not supported")),
            };
            let length = bytes.len() as u64;
            (ct, Box::new(Cursor::new(bytes)), length)
        }
    };
    builder = builder.header("Content-Length", length);
    if let Some(ct) = content_type
        && !has_content_type
    {
        builder = builder.header("Content-Type", ct);
    }

    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        // A whole minute plus time for the body at a slow 32 KB/s, so a long recording still goes through.
        .timeout_global(Some(Duration::from_secs(60 + length / (32 * 1024))))
        .timeout_resolve(Some(Duration::from_secs(5)))
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_recv_response(Some(Duration::from_secs(20)))
        .timeout_recv_body(Some(Duration::from_secs(20)))
        .user_agent(concat!("snapy/", env!("CARGO_PKG_VERSION")))
        .build()
        .into();
    let host = url.split('/').nth(2).unwrap_or(&url).to_string();
    let reply = agent.run(builder.body(ureq::SendBody::from_reader(body.as_mut()))?);
    let mut reply = reply.map_err(|e| anyhow!(tr!("{host} не отвечает: {e}", "{host} doesn't answer: {e}")))?;
    let status = reply.status().as_u16();
    let response_url = reply.get_uri().to_string();
    let headers = reply
        .headers()
        .iter()
        .map(|(k, v)| (k.as_str().to_string(), v.to_str().unwrap_or_default().to_string()))
        .collect();
    let text = reply.body_mut().with_config().limit(16 << 20).read_to_string()
        .with_context(|| tr!("Не получилось прочитать ответ {host} (HTTP {status})", "Couldn't read the answer from {host} (HTTP {status})"))?;
    let response = Response { body: text, headers, url: response_url };
    let ctx = Ctx { file_name, response: Some(&response) };

    if !(200..300).contains(&status) {
        let detail = if uploader.error_message.trim().is_empty() {
            snippet(&response.body)
        } else {
            expand(&uploader.error_message, &ctx).unwrap_or_else(|_| snippet(&response.body))
        };
        bail!(tr!("{host} ответил {status}{}", "{host} answered {status}{}", if detail.is_empty() { String::new() } else { format!(": {detail}") }));
    }
    let link = if uploader.url.trim().is_empty() { response.body.trim().to_string() } else { expand(&uploader.url, &ctx)? };
    let link = link.trim().to_string();
    if !(link.starts_with("http://") || link.starts_with("https://")) {
        bail!(tr!("{host} не дал ссылку: {}", "{host} gave no link: {}", snippet(if link.is_empty() { &response.body } else { &link })));
    }
    let deletion_url = (!uploader.deletion_url.trim().is_empty())
        .then(|| expand(&uploader.deletion_url, &ctx).ok())
        .flatten()
        .filter(|u| !u.trim().is_empty());
    Ok(Uploaded { url: link, deletion_url })
}

fn snippet(text: &str) -> String {
    let t = text.trim();
    let cut: String = t.chars().take(160).collect();
    if cut.len() < t.len() { format!("{cut}…") } else { cut }
}

fn mime_type(file_name: &str) -> &'static str {
    let ext = file_name.rsplit('.').next().unwrap_or_default().to_ascii_lowercase();
    match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "txt" => "text/plain",
        _ => "application/octet-stream",
    }
}

fn random_u64() -> u64 {
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos());
    h.finish()
}

fn multipart_parts(fields: &[(String, String)], file_field: &str, file_name: &str, mime: &str) -> (String, Vec<u8>, Vec<u8>) {
    let boundary = format!("----snapy{:016x}", random_u64());
    let quote = |s: &str| s.replace('"', "%22").replace(['\r', '\n'], " ");
    let mut body = Vec::with_capacity(512);
    for (k, v) in fields {
        body.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{}\"\r\n\r\n", quote(k)).as_bytes());
        body.extend_from_slice(v.as_bytes());
        body.extend_from_slice(b"\r\n");
    }
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"{}\"; filename=\"{}\"\r\nContent-Type: {mime}\r\n\r\n",
            quote(file_field),
            quote(file_name)
        )
        .as_bytes(),
    );
    (format!("multipart/form-data; boundary={boundary}"), body, format!("\r\n--{boundary}--\r\n").into_bytes())
}

fn data_template(data: &str, name: &str, json: bool) -> String {
    let name = if json {
        let escaped = serde_json::to_string(name).unwrap();
        escaped[1..escaped.len()-1].to_owned()
    } else {
        name.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('\"', "&quot;").replace('\'', "&apos;")
    };
    data.replace("{input}", "").replace("{filename}", &name)
}

fn form_encode(pairs: &[(String, String)]) -> String {
    let enc = |s: &str| {
        let mut out = String::new();
        for b in s.bytes() {
            match b {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
                _ => out.push_str(&format!("%{b:02X}")),
            }
        }
        out
    };
    pairs.iter().map(|(k, v)| format!("{}={}", enc(k), enc(v))).collect::<Vec<_>>().join("&")
}

fn base64(bytes: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = (chunk[0] as u32) << 16 | (*chunk.get(1).unwrap_or(&0) as u32) << 8 | *chunk.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(T[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------- syntax

/// Expands ShareX syntax: `{response}`, `{json:data.link}`, `{regex:pattern|group}`,
/// `{header:name}`, `{filename}`, `{random:a|b}`, `{base64:text}`, `{responseurl}`.
/// `\{`, `\}` and `\\` are literal.
fn expand(template: &str, ctx: &Ctx) -> Result<String> {
    let chars: Vec<char> = template.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '\\' if matches!(chars.get(i + 1), Some('{' | '}' | '\\')) => {
                out.push(chars[i + 1]);
                i += 2;
            }
            '{' => {
                let mut depth = 0;
                let mut j = i;
                while j < chars.len() {
                    match chars[j] {
                        '\\' => j += 1,
                        '{' => depth += 1,
                        '}' => {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        _ => {}
                    }
                    j += 1;
                }
                ensure!(j < chars.len(), "незакрытая {{ в «{template}»");
                let inner: String = chars[i + 1..j].iter().collect();
                out.push_str(&call(&inner, ctx)?);
                i = j + 1;
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    Ok(out)
}

fn call(inner: &str, ctx: &Ctx) -> Result<String> {
    let (name, arg) = inner.split_once(':').unwrap_or((inner, ""));
    let name = name.trim().to_ascii_lowercase();
    let response = || ctx.response.ok_or_else(|| anyhow!("{{{name}}} есть только в ответе сервера"));
    Ok(match name.as_str() {
        "filename" => ctx.file_name.to_string(),
        "input" => String::new(),
        "response" => response()?.body.clone(),
        "responseurl" => response()?.url.clone(),
        "header" => {
            let key = expand(arg, ctx)?;
            response()?.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(key.trim())).map(|(_, v)| v.clone()).unwrap_or_default()
        }
        "json" => json_path(&response()?.body, &expand(arg, ctx)?)?,
        "regex" => {
            let (pattern, group) = match arg.rsplit_once('|') {
                Some((p, g)) if !g.is_empty() && g.chars().all(|c| c.is_alphanumeric() || c == '_') => (p, g),
                _ => (arg, "0"),
            };
            let pattern = pattern.replace("\\{", "{").replace("\\}", "}");
            let re = regex::Regex::new(&pattern).with_context(|| format!("плохое регулярное выражение «{pattern}»"))?;
            let body = &response()?.body;
            let caps = re.captures(body).ok_or_else(|| anyhow!("в ответе нет «{pattern}»: {}", snippet(body)))?;
            let m = match group.parse::<usize>() {
                Ok(n) => caps.get(n),
                Err(_) => caps.name(group),
            };
            m.map(|m| m.as_str().to_string()).unwrap_or_default()
        }
        "random" => {
            let options: Vec<&str> = arg.split('|').collect();
            let pick = options[(random_u64() % options.len() as u64) as usize];
            expand(pick, ctx)?
        }
        "base64" => base64(expand(arg, ctx)?.as_bytes()),
        other => bail!("{{{other}}} не поддерживается"),
    })
}

/// `data.link`, `files[0].url`, `$.data['link']`.
fn json_path(body: &str, path: &str) -> Result<String> {
    let value: serde_json::Value =
        serde_json::from_str(body).map_err(|_| anyhow!("сервер ответил не json: {}", snippet(body)))?;
    let mut cur = &value;
    let path = path.trim().trim_start_matches('$');
    let mut rest = path;
    while !rest.is_empty() {
        let next;
        if let Some(r) = rest.strip_prefix('.') {
            rest = r;
            continue;
        } else if let Some(r) = rest.strip_prefix('[') {
            let end = r.find(']').ok_or_else(|| anyhow!("незакрытая [ в «{path}»"))?;
            let key = r[..end].trim().trim_matches(|c| c == '\'' || c == '"');
            cur = match key.parse::<usize>() {
                Ok(n) => cur.get(n),
                Err(_) => cur.get(key),
            }
            .ok_or_else(|| anyhow!(tr!("В ответе нет «{path}»: {}", "The answer has no «{path}»: {}", snippet(body))))?;
            next = &r[end + 1..];
        } else {
            let end = rest.find(['.', '[']).unwrap_or(rest.len());
            cur = cur.get(&rest[..end]).ok_or_else(|| anyhow!(tr!("В ответе нет «{path}»: {}", "The answer has no «{path}»: {}", snippet(body))))?;
            next = &rest[end..];
        }
        rest = next;
    }
    Ok(match cur {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Null => String::new(),
        v => v.to_string(),
    })
}

