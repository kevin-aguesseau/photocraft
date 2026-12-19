//! OpenAI's image API: one picture per request, made new or from a picture and a mask.
//!
//! Requests are JSON with the pictures inside and `store: false`, so OpenAI keeps no edit to
//! continue from. Pictures stay base64 on this side: the app reads and writes their pixels.

use std::sync::atomic::AtomicBool;

use serde_json::{Value, json};

use crate::openai::{ApiError, HttpTransport};
use crate::toolbox::Picture;

/// USD per million tokens: text in, picture in, picture out. The same for both models.
const PRICE: (f64, f64, f64) = (5.0, 8.0, 30.0);

/// How pictures are made: which model, how carefully, how large.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Quality {
    Fast,
    #[default]
    Best,
}

impl Quality {
    pub fn model(self) -> &'static str {
        match self {
            Quality::Fast => "gpt-image-2.6-flare",
            Quality::Best => "gpt-image-2.6-sunburst",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Quality::Fast => "GPT-Image-2.6 Flare",
            Quality::Best => "GPT-Image-2.6 Sunburst",
        }
    }

    fn rendering(self) -> &'static str {
        match self {
            Quality::Fast => "medium",
            Quality::Best => "high",
        }
    }

    /// About how many pixels to ask for at most.
    pub fn budget(self) -> u32 {
        match self {
            Quality::Fast => 1_500_000,
            Quality::Best => 3_700_000,
        }
    }
}

/// A picture to make.
#[derive(Clone, Debug, PartialEq)]
pub struct Order {
    pub prompt: String,
    /// The picture to start from, a base64 PNG; without one a new picture is made.
    pub image: Option<String>,
    /// Transparent where `image` may change, a base64 PNG of its size.
    pub mask: Option<String>,
    /// What the person drew over `image`, a base64 PNG of its size, transparent elsewhere. The API
    /// takes this or a mask, not both.
    pub markup: Option<String>,
    /// Pictures to take something from; they come after `image`.
    pub references: Vec<Picture>,
    pub size: (u32, u32),
    pub quality: Quality,
    /// How much the model plans first: "low" keeps closest to the picture it is given.
    pub complexity: &'static str,
    pub transparent: bool,
}

/// A picture that was made.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Painted {
    /// A base64 PNG.
    pub picture: String,
    /// Estimated from the tokens used, US dollars.
    pub cost: f64,
}

/// Something that makes pictures.
pub trait Painter: Send {
    fn paint(&mut self, order: &Order, cancel: &AtomicBool) -> Result<Painted, ApiError>;
}

/// The address under the API and the body for `order`.
pub fn request(order: &Order) -> (&'static str, Value) {
    let mut body = json!({
        "model": order.quality.model(),
        "prompt": order.prompt,
        "n": 1,
        "size": format!("{}x{}", order.size.0, order.size.1),
        "quality": order.quality.rendering(),
        "complexity": order.complexity,
        "output_format": "png",
        "background": if order.transparent { "transparent" } else { "opaque" },
    });
    let png = |data: &str| json!({"image_url": format!("data:image/png;base64,{data}")});
    let mut images: Vec<Value> = order.image.iter().map(|i| png(i)).collect();
    images.extend(order.references.iter().map(|r| json!({"image_url": format!("data:{};base64,{}", r.mime, r.data)})));
    if images.is_empty() {
        return ("images/generations", body);
    }
    body["images"] = json!(images);
    body["store"] = json!(false);
    if let Some(markup) = &order.markup {
        body["markup"] = png(markup);
    } else if let Some(mask) = &order.mask {
        body["mask"] = png(mask);
    }
    ("images/edits", body)
}

/// The picture in a reply.
pub fn read(reply: &[u8]) -> Result<Painted, ApiError> {
    let mut v: Value = serde_json::from_slice(reply).map_err(|_| ApiError::Protocol("a reply that isn't JSON".into()))?;
    let Some(Value::String(picture)) = v.pointer_mut("/data/0/b64_json").map(Value::take) else {
        return Err(ApiError::Protocol("a reply without a picture".into()));
    };
    let n = |v: &Value| v.as_f64().unwrap_or(0.0);
    let usage = &v["usage"];
    let text = n(&usage["input_tokens_details"]["text_tokens"]);
    let pictures = n(&usage["input_tokens"]) - text;
    let cost = (text * PRICE.0 + pictures.max(0.0) * PRICE.1 + n(&usage["output_tokens"]) * PRICE.2) / 1_000_000.0;
    Ok(Painted { picture, cost })
}

/// What a refusal means here, where it differs from a chat request's.
pub fn refusal(status: u16, body: &[u8]) -> Option<ApiError> {
    let error = serde_json::from_slice::<Value>(body).ok().map(|v| v["error"].clone()).unwrap_or_default();
    if error["code"] == "moderation_blocked" {
        return Some(ApiError::Blocked);
    }
    // A key that works for chat can still be turned away: image models need a verified organization.
    (status == 403).then(|| ApiError::Http { status, message: error["message"].as_str().unwrap_or("this account may not use the image model yet").to_string() })
}

impl Painter for HttpTransport {
    fn paint(&mut self, order: &Order, cancel: &AtomicBool) -> Result<Painted, ApiError> {
        let (path, body) = request(order);
        read(&self.exchange(path, &body, refusal, cancel)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn order() -> Order {
        Order {
            prompt: "a boat".into(),
            image: Some("SU1H".into()),
            mask: Some("TUFTSw==".into()),
            markup: None,
            references: Vec::new(),
            size: (1536, 1024),
            quality: Quality::Best,
            complexity: "low",
            transparent: false,
        }
    }

    #[test]
    fn an_edit_carries_its_pictures_and_is_not_kept() {
        let (path, body) = request(&order());
        assert_eq!((path, &body["store"], &body["size"]), ("images/edits", &json!(false), &json!("1536x1024")));
        assert_eq!(body["images"][0]["image_url"], "data:image/png;base64,SU1H");
        assert_eq!(body["mask"]["image_url"], "data:image/png;base64,TUFTSw==");
        let (path, body) = request(&Order { image: None, mask: None, transparent: true, ..order() });
        assert_eq!((path, &body["background"]), ("images/generations", &json!("transparent")));
        assert!(body.get("images").is_none() && body.get("mask").is_none());
    }

    #[test]
    fn references_follow_the_picture_and_marks_go_without_a_mask() {
        let sofa = Picture { data: "U09GQQ==".into(), mime: "image/jpeg" };
        let (_, body) = request(&Order { references: vec![sofa.clone()], markup: Some("TUFSSw==".into()), ..order() });
        assert_eq!(body["images"][0]["image_url"], "data:image/png;base64,SU1H");
        assert_eq!(body["images"][1]["image_url"], "data:image/jpeg;base64,U09GQQ==");
        assert!(body["markup"].is_object() && body.get("mask").is_none(), "the API refuses both together");
        // A new picture after a reference is an edit to the API, and is not kept either.
        let (path, body) = request(&Order { image: None, mask: None, references: vec![sofa], ..order() });
        assert_eq!((path, &body["store"]), ("images/edits", &json!(false)));
    }

    #[test]
    fn a_reply_gives_the_picture_and_what_it_cost() {
        let reply = json!({"data": [{"b64_json": "UE5H"}], "usage": {"input_tokens": 1_100_000, "output_tokens": 1_000_000,
            "input_tokens_details": {"text_tokens": 100_000, "image_tokens": 1_000_000}}});
        let painted = read(reply.to_string().as_bytes()).unwrap();
        assert_eq!(painted.picture, "UE5H");
        assert!((painted.cost - 38.5).abs() < 1e-9, "{}", painted.cost);
        assert!(read(b"{\"data\": []}").is_err() && read(b"<html>").is_err());
    }

    #[test]
    fn a_blocked_picture_and_an_unverified_account_say_so() {
        assert_eq!(refusal(400, br#"{"error":{"code":"moderation_blocked","message":"x"}}"#), Some(ApiError::Blocked));
        let e = refusal(403, br#"{"error":{"message":"Your organization must be verified"}}"#).unwrap();
        assert!(e.to_string().contains("must be verified"), "{e}");
        assert_eq!(refusal(429, b"{}"), None);
    }
}
