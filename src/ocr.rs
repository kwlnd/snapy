//! Text and QR codes off a picture.
//!
//! Text comes from the recognizer built into Windows (`Windows.Media.Ocr`),
//! offline, in the languages of the user's profile that have an OCR pack
//! (Russian and English here). QR codes are decoded by `rqrr`.

use anyhow::{Context, Result, bail};
use image::RgbaImage;

use crate::geom::IRect;
use windows::Graphics::Imaging::{BitmapAlphaMode, BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;
use windows::Security::Cryptography::CryptographicBuffer;

/// Small text reads better a little bigger: pictures lower than this are
/// scaled up before recognition.
const MIN_HEIGHT: u32 = 60;

/// The text on `image`, line by line ("" when there is none).
///
/// Each engine reads one script: the English one turns Russian into look-alike
/// Latin ("0630P" for "Обзор"). So every installed language reads the picture
/// and the result whose words do not mix scripts wins (ties: the profile's
/// first language).
pub fn text(image: &RgbaImage) -> Result<String> {
    if image.width() == 0 || image.height() == 0 {
        return Ok(String::new());
    }
    let first = OcrEngine::TryCreateFromUserProfileLanguages().context(crate::lang::t(
        "Нет распознавания текста для языков Windows: добавь язык с «Оптическим распознаванием» в параметрах",
        "No text recognition for the Windows languages: add a language with «Optical character recognition» in Settings",
    ))?;
    let max = OcrEngine::MaxImageDimension()?;
    let mut image = std::borrow::Cow::Borrowed(image);
    if image.height() < MIN_HEIGHT {
        let k = MIN_HEIGHT.div_ceil(image.height()).min(4);
        image = std::borrow::Cow::Owned(image::imageops::resize(&*image, image.width() * k, image.height() * k, image::imageops::FilterType::CatmullRom));
    }
    if image.width() > max || image.height() > max {
        let k = max as f32 / image.width().max(image.height()) as f32;
        let (w, h) = (((image.width() as f32 * k) as u32).max(1), ((image.height() as f32 * k) as u32).max(1));
        image = std::borrow::Cow::Owned(image::imageops::resize(&*image, w, h, image::imageops::FilterType::Triangle));
    }
    let mut bgra = image.as_raw().clone();
    for px in bgra.chunks_exact_mut(4) {
        px.swap(0, 2);
    }
    let buffer = CryptographicBuffer::CreateFromByteArray(&bgra)?;
    let bitmap = SoftwareBitmap::CreateCopyWithAlphaFromBuffer(&buffer, BitmapPixelFormat::Bgra8, image.width() as i32, image.height() as i32, BitmapAlphaMode::Premultiplied)?;
    let mut engines = vec![first];
    let first_tag = engines[0].RecognizerLanguage().and_then(|l| l.LanguageTag()).map(|t| t.to_string_lossy()).unwrap_or_default();
    if let Ok(list) = OcrEngine::AvailableRecognizerLanguages() {
        for language in list {
            let same = language.LanguageTag().is_ok_and(|t| t.to_string_lossy() == first_tag);
            if !same && let Ok(engine) = OcrEngine::TryCreateFromLanguage(&language) {
                engines.push(engine);
            }
        }
    }
    let mut best: Option<(i32, String)> = None;
    for engine in engines {
        let result = engine.RecognizeAsync(&bitmap)?.join()?;
        let mut lines = Vec::new();
        for line in result.Lines()? {
            lines.push(line.Text()?.to_string_lossy());
        }
        let text = lines.join("\n");
        let score = score(&text);
        if best.as_ref().is_none_or(|(b, _)| score > *b) {
            best = Some((score, text));
        }
    }
    Ok(best.map(|(_, text)| text).unwrap_or_default())
}

/// How believable a reading is: words in one script count for it, words that
/// mix Latin and Cyrillic, or letters and digits, count against it.
fn score(text: &str) -> i32 {
    let mut score = 0;
    for word in text.split_whitespace() {
        let latin = word.chars().any(|c| c.is_ascii_alphabetic());
        let cyrillic = word.chars().any(|c| ('\u{0400}'..='\u{04FF}').contains(&c));
        let digit = word.chars().any(|c| c.is_ascii_digit());
        if (latin && cyrillic) || ((latin || cyrillic) && digit) {
            score -= 2;
        } else if latin || cyrillic || digit {
            score += 1;
        }
    }
    score
}

/// Languages text can be read in (BCP-47 tags, e.g. `ru`, `en-US`).
pub fn languages() -> Vec<String> {
    OcrEngine::AvailableRecognizerLanguages()
        .map(|list| list.into_iter().filter_map(|l| l.LanguageTag().ok()).map(|t| t.to_string_lossy()).collect())
        .unwrap_or_default()
}

/// Every QR code on `image`, decoded.
pub fn qr(image: &RgbaImage) -> Vec<String> {
    let full = IRect::new(0, 0, image.width() as i32, image.height() as i32);
    let mut found = qr_in(image, full);
    // On a whole busy screen the finder patterns drown: look again piece by
    // piece (pieces overlap by half, so any code up to half a piece fits one).
    if found.is_empty() && (image.width() > QR_TILE || image.height() > QR_TILE) {
        let step = QR_TILE as i32 / 2;
        let mut y = 0;
        while y < full.y1 {
            let mut x = 0;
            while x < full.x1 {
                for code in qr_in(image, IRect::new(x, y, (x + QR_TILE as i32).min(full.x1), (y + QR_TILE as i32).min(full.y1))) {
                    if !found.contains(&code) {
                        found.push(code);
                    }
                }
                if x + QR_TILE as i32 >= full.x1 {
                    break;
                }
                x += step;
            }
            if y + QR_TILE as i32 >= full.y1 {
                break;
            }
            y += step;
        }
    }
    found
}

/// Side of the pieces a big picture is searched in for QR codes.
const QR_TILE: u32 = 640;

fn qr_in(image: &RgbaImage, r: IRect) -> Vec<String> {
    let (w, h) = (r.width().max(0) as usize, r.height().max(0) as usize);
    if w == 0 || h == 0 {
        return Vec::new();
    }
    let luma = |x: usize, y: usize| {
        let p = image.get_pixel(r.x0 as u32 + x as u32, r.y0 as u32 + y as u32).0;
        ((p[0] as u32 * 299 + p[1] as u32 * 587 + p[2] as u32 * 114) / 1000) as u8
    };
    let mut prepared = rqrr::PreparedImage::prepare_from_greyscale(w, h, luma);
    prepared.detect_grids().into_iter().filter_map(|grid| grid.decode().ok().map(|(_, content)| content)).collect()
}

/// `qr`, or an error saying there was none.
pub fn one_qr(image: &RgbaImage) -> Result<String> {
    let mut found = qr(image);
    if found.is_empty() {
        bail!(crate::lang::t("QR-код не найден", "No QR code found"));
    }
    Ok(found.remove(0))
}

