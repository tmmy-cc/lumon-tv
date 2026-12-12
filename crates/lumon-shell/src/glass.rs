//! The glass protocol between the page and the shell, and the geometry of the panels.
//!
//! The page posts one JSON text through the script message handler `glass`
//! (`window.webkit.messageHandlers.glass.postMessage(JSON.stringify(message))`; a plain object is accepted too) whenever
//! the panels change:
//!
//! ```json
//! {"v":1,"page":{"w":1920,"h":1080},"source":"video","panels":[{"x":120,"y":80,"w":600,"h":300,"r":28}],
//!  "look":{"bezel":120,"strength":170,"dispersion":0.12,"frost":2,"frostEdge":12,"darken":0.24,"lift":0.03}}
//! ```
//!
//! - `page` is the size of the page in CSS px; the panels and the look are in the same px and the shell scales them to the
//!   display. `source` is `"video"` (the picture behind the glass is the frame on the video layer) or `"none"`.
//! - `panels` lists the rectangles from the back to the front; an empty list takes the glass away. `r` is the corner radius.
//! - `look` is optional, and so is each of its fields; the defaults are those of `defaultLook` in `liquid-glass.ts`.
//!
//! Further fields and messages (all optional, the version stays 1):
//!
//! - a panel may carry `a`, its opacity from 0 to 1 (default 1): the page fades its panels and posts the position every frame
//!   of a transition. A panel at 0 is not drawn.
//! - `source` may be `"page"`: the glass shows a snapshot of the page that the shell took before (see below) instead of the
//!   video. `scrim` (`{"r":6,"g":7,"b":10,"a":0.78}`, the defaults) is the colour and opacity that the dialog puts over the
//!   page, mixed into the snapshot by the shader because the snapshot is taken without the scrim. Without a snapshot the glass
//!   is translucent.
//! - `{"v":1,"op":"snapshot","id":N}` (N > 0) asks for a snapshot of the page. The page sends it after it rendered a frame
//!   without the dialog and waits for `window.lumonGlass.snapshot === N` (the event `lumonglass` carries it) before it shows
//!   the dialog. The shell copies the page buffer that is on the display on the GPU as soon as the display has flipped to it,
//!   gives the request up after 1.5 s, and keeps the copy while the glass is up. `id` 0 drops the snapshot (the dialog closed); a panels message whose
//!   source is not `"page"` drops it too. A snapshot request starts the glass pass like a panel does.
//!
//! The shell answers on every message and on every change of its state by running a script in the page that sets
//! `window.lumonGlass = {active, reason, snapshot}` and dispatches the event `lumonglass` (detail: the same object). While `active`
//! is false the page draws its panels itself; while it is true the shell draws the glass under the page and the page
//! draws its panels transparent. The handler exists only when the shell offers the glass.

use crate::anim::{Anim, Ease, Timing};
use serde_json::Value;
use std::time::Instant;

/// The most panels one message may carry.
pub const MAX_PANELS: usize = 16;
/// The longest message the shell reads.
pub const MAX_BYTES: usize = 16 * 1024;

/// The look of the glass in px of the page (`GlassLook` in `liquid-glass.ts`, without the radius, which is per panel).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    pub bezel: f32,
    pub strength: f32,
    pub dispersion: f32,
    pub frost: f32,
    pub frost_edge: f32,
    pub darken: f32,
    pub lift: f32,
}

impl Default for Look {
    fn default() -> Look {
        Look { bezel: 120.0, strength: 170.0, dispersion: 0.12, frost: 2.0, frost_edge: 12.0, darken: 0.24, lift: 0.03 }
    }
}

/// What the glass shows behind it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    None,
    Video,
    /// A snapshot of the page that the shell took.
    Page,
}

/// The scrim of a dialog over the page: colour 0..255 and opacity.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Scrim {
    pub rgb: [f32; 3],
    pub a: f32,
}

impl Default for Scrim {
    fn default() -> Scrim {
        Scrim { rgb: [6.0, 7.0, 10.0], a: 0.78 }
    }
}

/// A panel in px of the page.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Panel {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub r: f32,
    /// Opacity, 0..1.
    pub a: f32,
    /// How the panel gets to its place and its opacity, when the page has a transition running.
    pub anim: Option<Anim>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Message {
    /// When the message arrived: the clock of the animations of its panels.
    pub received: Instant,
    pub page: (f32, f32),
    pub source: Source,
    pub scrim: Scrim,
    pub panels: Vec<Panel>,
    pub look: Look,
    /// The player controls' two dark gradients, which the shell draws under the glass (see `osd_alpha`).
    pub osd: Option<Osd>,
}

/// The dark gradients of the player controls over the video (the top 320 px and the bottom 440 px of the page): their opacity at the end
/// of the message and, when the controls fade, how.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Osd {
    pub a: f32,
    pub anim: Option<Anim>,
}

const LIMIT: f64 = 16384.0;

fn number(value: &Value, what: &str) -> Result<f32, String> {
    let n = value.as_f64().ok_or_else(|| format!("{what} is not a number"))?;
    if !n.is_finite() || n.abs() > LIMIT {
        return Err(format!("{what} is out of range"));
    }
    Ok(n as f32)
}

fn optional(object: &Value, key: &str, default: f32, what: &str) -> Result<f32, String> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(v) => number(v, what),
    }
}

fn look(value: Option<&Value>) -> Result<Look, String> {
    let mut look = Look::default();
    let Some(object) = value.filter(|v| !v.is_null()) else { return Ok(look) };
    if !object.is_object() {
        return Err("look is not an object".into());
    }
    look.bezel = optional(object, "bezel", look.bezel, "look.bezel")?.max(1.0);
    look.strength = optional(object, "strength", look.strength, "look.strength")?;
    look.dispersion = optional(object, "dispersion", look.dispersion, "look.dispersion")?;
    look.frost = optional(object, "frost", look.frost, "look.frost")?.max(0.0);
    look.frost_edge = optional(object, "frostEdge", look.frost_edge, "look.frostEdge")?.max(0.0);
    look.darken = optional(object, "darken", look.darken, "look.darken")?.clamp(0.0, 1.0);
    look.lift = optional(object, "lift", look.lift, "look.lift")?.clamp(0.0, 1.0);
    Ok(look)
}

fn timing(v: &Value, what: &str) -> Result<Timing, String> {
    if !v.is_object() {
        return Err(format!("{what} is not an object"));
    }
    let ms = number(v.get("ms").ok_or_else(|| format!("{what} has no ms"))?, &format!("{what}.ms"))?;
    if !(1.0..=10_000.0).contains(&ms) {
        return Err(format!("{what}.ms is out of range"));
    }
    let delay = optional(v, "delay", 0.0, &format!("{what}.delay"))?.clamp(0.0, 10_000.0);
    let t = optional(v, "t", 0.0, &format!("{what}.t"))?.clamp(0.0, 20_000.0);
    let ease = match v.get("ease").and_then(Value::as_str) {
        None => Ease::parse("ease")?,
        Some(text) => Ease::parse(text).map_err(|e| format!("{what}: {e}"))?,
    };
    Ok(Timing { ms, delay, ease, t })
}

fn anim(v: &Value, what: &str) -> Result<Anim, String> {
    if !v.is_object() {
        return Err(format!("{what} is not an object"));
    }
    let dx = optional(v, "dx", 0.0, &format!("{what}.dx"))?.clamp(-2000.0, 2000.0);
    let dy = optional(v, "dy", 0.0, &format!("{what}.dy"))?.clamp(-2000.0, 2000.0);
    let a0 = optional(v, "a0", 0.0, &format!("{what}.a0"))?.clamp(0.0, 1.0);
    let pos = v.get("pos").filter(|t| !t.is_null()).map(|t| timing(t, &format!("{what}.pos"))).transpose()?;
    let alpha = v.get("alpha").filter(|t| !t.is_null()).map(|t| timing(t, &format!("{what}.alpha"))).transpose()?;
    Ok(Anim { dx, dy, a0, pos, alpha })
}

/// Reads a message of the page. The whole message is refused when a field is wrong, so that the shell keeps the panels of
/// the message before.
pub fn parse(text: &str) -> Result<Message, String> {
    if text.len() > MAX_BYTES {
        return Err(format!("the message has {} bytes", text.len()));
    }
    let root: Value = serde_json::from_str(text).map_err(|e| format!("not JSON: {e}"))?;
    match root.get("v").and_then(Value::as_u64) {
        Some(1) => {}
        Some(v) => return Err(format!("protocol version {v} is not supported")),
        None => return Err("no protocol version".into()),
    }
    let page = root.get("page").ok_or("no page size")?;
    let page = (number(page.get("w").ok_or("no page.w")?, "page.w")?, number(page.get("h").ok_or("no page.h")?, "page.h")?);
    if page.0 < 64.0 || page.1 < 64.0 {
        return Err("page size is too small".into());
    }
    let source = match root.get("source").and_then(Value::as_str) {
        None | Some("none") => Source::None,
        Some("video") => Source::Video,
        Some("page") => Source::Page,
        Some(other) => return Err(format!("unknown source {other}")),
    };
    let list = root.get("panels").and_then(Value::as_array).ok_or("no panels list")?;
    if list.len() > MAX_PANELS {
        return Err(format!("more than {MAX_PANELS} panels"));
    }
    let mut panels = Vec::with_capacity(list.len());
    for (i, p) in list.iter().enumerate() {
        let field = |key: &str| number(p.get(key).ok_or_else(|| format!("panel {i} has no {key}"))?, &format!("panel {i}.{key}"));
        let (x, y, w, h) = (field("x")?, field("y")?, field("w")?, field("h")?);
        if w < 1.0 || h < 1.0 {
            return Err(format!("panel {i} has no size"));
        }
        let r = optional(p, "r", 0.0, &format!("panel {i}.r"))?.clamp(0.0, 0.5 * w.min(h));
        let a = optional(p, "a", 1.0, &format!("panel {i}.a"))?.clamp(0.0, 1.0);
        let anim = match p.get("anim").filter(|v| !v.is_null()) {
            None => None,
            Some(v) => Some(anim(v, &format!("panel {i}.anim"))?),
        };
        panels.push(Panel { x, y, w, h, r, a, anim });
    }
    let scrim = match root.get("scrim").filter(|v| !v.is_null()) {
        None => Scrim::default(),
        Some(o) if o.is_object() => {
            let d = Scrim::default();
            Scrim {
                rgb: [
                    optional(o, "r", d.rgb[0], "scrim.r")?.clamp(0.0, 255.0),
                    optional(o, "g", d.rgb[1], "scrim.g")?.clamp(0.0, 255.0),
                    optional(o, "b", d.rgb[2], "scrim.b")?.clamp(0.0, 255.0),
                ],
                a: optional(o, "a", d.a, "scrim.a")?.clamp(0.0, 1.0),
            }
        }
        Some(_) => return Err("scrim is not an object".into()),
    };
    let osd = match root.get("osd").filter(|v| !v.is_null()) {
        None => None,
        Some(o) if o.is_object() => Some(Osd {
            a: optional(o, "a", 1.0, "osd.a")?.clamp(0.0, 1.0),
            anim: o.get("anim").filter(|v| !v.is_null()).map(|v| anim(v, "osd.anim")).transpose()?,
        }),
        Some(_) => return Err("osd is not an object".into()),
    };
    Ok(Message { received: Instant::now(), page, source, scrim, panels, look: look(root.get("look"))?, osd })
}

/// What the page sent.
#[derive(Clone, Debug, PartialEq)]
pub enum Incoming {
    Panels(Message),
    /// A snapshot of the page was asked for (`id` > 0) or dropped (0).
    Snapshot(u64),
}

/// Reads a message of the page, whatever it asks for.
pub fn parse_incoming(text: &str) -> Result<Incoming, String> {
    if text.len() > MAX_BYTES {
        return Err(format!("the message has {} bytes", text.len()));
    }
    let root: Value = serde_json::from_str(text).map_err(|e| format!("not JSON: {e}"))?;
    match root.get("op").and_then(Value::as_str) {
        None => parse(text).map(Incoming::Panels),
        Some("snapshot") => {
            if root.get("v").and_then(Value::as_u64) != Some(1) {
                return Err("no protocol version 1".into());
            }
            let id = root.get("id").and_then(Value::as_u64).ok_or("the snapshot has no id")?;
            Ok(Incoming::Snapshot(id))
        }
        Some(other) => Err(format!("unknown op {other}")),
    }
}

/// A panel in px of the display. `x` and `y` count from the top left corner.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PanelPx {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub radius: f32,
}

/// A rectangle in the rows of the shell's buffers. Row 0 is the top of the screen, which is the first row of the dma-buf, and
/// the glass vertex stage (`FLIP_Y`) draws accordingly.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GlRect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl PanelPx {
    /// The viewport that maps the shader's quad (-1..1) onto the panel; it may reach beyond the display.
    pub fn viewport(&self) -> GlRect {
        GlRect { x: self.x, y: self.y, w: self.w, h: self.h }
    }

    /// The part of the panel that lies on the display, with `margin` px around it for the soft edge; None when nothing of the
    /// panel is on the display.
    pub fn scissor(&self, screen: (i32, i32), margin: i32) -> Option<GlRect> {
        let x0 = (self.x - margin).max(0);
        let y0 = (self.y - margin).max(0);
        let x1 = (self.x + self.w + margin).min(screen.0);
        let y1 = (self.y + self.h + margin).min(screen.1);
        (x1 > x0 && y1 > y0).then_some(GlRect { x: x0, y: y0, w: x1 - x0, h: y1 - y0 })
    }
}

/// The share of a panel's shorter side between its edge and the inner border (`BEZEL_SHARE` in `liquid-glass.ts`).
pub const BEZEL_SHARE: f32 = 0.25;

impl Look {
    /// The look for a panel of `w` x `h` px of the page (`lookFor` in `liquid-glass.ts`): the bevel is 25 % of the shorter side,
    /// and the shift and the frost at the edge grow with it. `self` is the reference look for a bevel of `self.bezel`.
    pub fn for_panel(&self, w: f32, h: f32) -> Look {
        let bezel = BEZEL_SHARE * w.min(h);
        let ratio = bezel / self.bezel;
        Look { bezel, strength: self.strength * ratio, frost_edge: self.frost.max(self.frost_edge * ratio), ..*self }
    }

    /// Every length of the look scaled by `s` (page px to display px).
    pub fn scaled(&self, s: f32) -> Look {
        Look { bezel: self.bezel * s, strength: self.strength * s, frost: self.frost * s, frost_edge: self.frost_edge * s, ..*self }
    }
}

/// A panel as the glass pass draws it: its rectangle on the display and its look, both in px of the display.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DrawPanel {
    pub rect: PanelPx,
    pub look: Look,
    /// Opacity, 0..1 now (a panel that is not opaque is drawn at full strength into the layer and blended in when the frame is made).
    pub alpha: f32,
    /// How far the panel is from its place now, in px of the display: the glass layer is drawn at the place and moved by this when the frame
    /// is made.
    pub shift: (f32, f32),
    /// The opacity the glass layer is drawn for (the gradients of the controls over the video follow it): the larger one of the start and the
    /// end of a fade.
    pub osd: f32,
}

/// The panels of a message in px of the display, whose size is `screen`, `now` being the time of the frame (the clock of the animations
/// started when the message arrived). Panels that do not touch the display or are not visible are left out.
pub fn to_display(message: &Message, screen: (i32, i32), now: Instant) -> Vec<DrawPanel> {
    let sx = screen.0 as f32 / message.page.0;
    let sy = screen.1 as f32 / message.page.1;
    let s = sx.min(sy);
    let elapsed = now.saturating_duration_since(message.received).as_secs_f32() * 1000.0;
    message
        .panels
        .iter()
        .filter_map(|p| {
            let ((ox, oy), alpha) = p.anim.map_or(((0.0, 0.0), p.a), |a| a.at(elapsed, p.a));
            // a panel on its way is kept from the first frame to the last, so that the glass layer keeps the same panels all along
            let running = p.anim.is_some_and(|a| !a.finished(elapsed));
            if alpha <= 0.004 && !running {
                return None;
            }
            let osd = match message.osd {
                Some(o) => o.a.max(o.anim.map_or(0.0, |a| a.a0)),
                None => p.anim.filter(|a| a.alpha.is_some()).map_or(p.a, |a| p.a.max(a.a0)),
            };
            Some(DrawPanel {
                rect: PanelPx {
                    x: (p.x * sx).round() as i32,
                    y: (p.y * sy).round() as i32,
                    w: ((p.w * sx).round() as i32).max(1),
                    h: ((p.h * sy).round() as i32).max(1),
                    radius: p.r * s,
                },
                look: message.look.for_panel(p.w, p.h).scaled(s),
                alpha,
                shift: (ox * sx, oy * sy),
                osd,
            })
        })
        .filter(|p| p.rect.scissor(screen, 0).is_some())
        .collect()
}

/// The opacity of the gradients of the controls `now`; 0 when the page sends none.
pub fn osd_alpha(message: &Message, now: Instant) -> f32 {
    let elapsed = now.saturating_duration_since(message.received).as_secs_f32() * 1000.0;
    message.osd.map_or(0.0, |o| o.anim.map_or(o.a, |a| a.at(elapsed, o.a).1))
}

/// Whether a panel of the message still has an animation to run `now`.
pub fn animating(message: &Message, now: Instant) -> bool {
    let elapsed = now.saturating_duration_since(message.received).as_secs_f32() * 1000.0;
    message.panels.iter().any(|p| p.anim.is_some_and(|a| !a.finished(elapsed))) || message.osd.and_then(|o| o.anim).is_some_and(|a| !a.finished(elapsed))
}

/// Where a picture lands on the display when it is fitted inside it: scale and offset (`containFit` in `liquid-glass.ts`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fit {
    pub scale: f32,
    pub x: f32,
    pub y: f32,
}

pub fn contain_fit(image: (f32, f32), page: (f32, f32)) -> Fit {
    let scale = (page.0 / image.0).min(page.1 / image.1);
    Fit { scale, x: (page.0 - image.0 * scale) / 2.0, y: (page.1 - image.1 * scale) / 2.0 }
}

/// The script that tells the page what the glass is doing. `reason` is plain text of the shell and goes into a JSON string.
pub fn status_script(active: bool, reason: Option<&str>, snapshot: u64) -> String {
    let reason = reason.map_or("null".to_string(), |r| Value::String(r.to_string()).to_string());
    format!("window.lumonGlass={{active:{active},reason:{reason},snapshot:{snapshot}}};window.dispatchEvent(new CustomEvent(\"lumonglass\",{{detail:window.lumonGlass}}));")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-3
    }

    const GOOD: &str = r#"{"v":1,"page":{"w":1920,"h":1080},"source":"video","panels":[{"x":120,"y":80,"w":600,"h":300,"r":28}]}"#;

    #[test]
    fn a_message_is_read_with_the_default_look() {
        let m = parse(GOOD).unwrap();
        assert_eq!(m.page, (1920.0, 1080.0));
        assert_eq!(m.source, Source::Video);
        assert_eq!(m.panels, vec![Panel { x: 120.0, y: 80.0, w: 600.0, h: 300.0, r: 28.0, a: 1.0, anim: None }]);
        assert_eq!(m.look, Look::default());
    }

    const ANIM: &str = r#"{"v":1,"page":{"w":1920,"h":1080},"source":"video","panels":[{"x":110,"y":768,"w":72,"h":72,"r":36,"a":1,"anim":{"dx":0,"dy":40,"a0":0,"pos":{"ms":380,"ease":"cubic-bezier(0.2, 0.8, 0.2, 1)","t":4},"alpha":{"ms":260,"ease":"ease"}}}]}"#;

    #[test]
    fn the_gradients_of_the_controls_fade_on_the_clock_of_the_message() {
        let text = r#"{"v":1,"page":{"w":1920,"h":1080},"source":"video","panels":[],"osd":{"a":0,"anim":{"a0":1,"alpha":{"ms":260,"ease":"linear"}}}}"#;
        let m = parse(text).unwrap();
        let at = |ms: u64| osd_alpha(&m, m.received + std::time::Duration::from_millis(ms));
        assert!((at(0) - 1.0).abs() < 1e-3 && (at(130) - 0.5).abs() < 1e-3 && at(300).abs() < 1e-3);
        assert!(animating(&m, m.received) && !animating(&m, m.received + std::time::Duration::from_millis(300)));
        assert_eq!(osd_alpha(&parse(GOOD).unwrap(), Instant::now()), 0.0);
        assert!(parse(r#"{"v":1,"page":{"w":1920,"h":1080},"panels":[],"osd":3}"#).is_err());
        let still = parse(r#"{"v":1,"page":{"w":1920,"h":1080},"panels":[{"x":0,"y":0,"w":50,"h":50}],"osd":{"a":0.4}}"#).unwrap();
        assert_eq!(to_display(&still, (1920, 1080), still.received)[0].osd, 0.4);
    }

    #[test]
    fn a_panel_may_describe_its_transition_once() {
        let m = parse(ANIM).unwrap();
        let a = m.panels[0].anim.unwrap();
        assert_eq!((a.dx, a.dy, a.a0), (0.0, 40.0, 0.0));
        let (pos, alpha) = (a.pos.unwrap(), a.alpha.unwrap());
        assert_eq!((pos.ms, pos.delay, pos.t), (380.0, 0.0, 4.0));
        assert_eq!((alpha.ms, alpha.t), (260.0, 0.0), "the easing defaults to ease and the clock to 0");
        assert!(parse(GOOD).unwrap().panels[0].anim.is_none());
    }

    #[test]
    fn a_wrong_transition_refuses_the_message() {
        for (patch, part) in [
            (r#""anim":{"pos":{"ms":0}}"#, "ms is out of range"),
            (r#""anim":{"pos":{"ease":"ease"}}"#, "has no ms"),
            (r#""anim":{"pos":{"ms":100,"ease":"bounce"}}"#, "unknown easing"),
            (r#""anim":{"alpha":3}"#, "not an object"),
            (r#""anim":4"#, "not an object"),
        ] {
            let text = format!(r#"{{"v":1,"page":{{"w":1920,"h":1080}},"panels":[{{"x":0,"y":0,"w":50,"h":50,{patch}}}]}}"#);
            assert!(parse(&text).unwrap_err().contains(part), "{patch}");
        }
    }

    #[test]
    fn the_glass_of_a_fading_panel_follows_the_clock_of_its_message_and_stays_where_the_layer_is_drawn() {
        let m = parse(ANIM).unwrap();
        let at = |ms: u64| to_display(&m, (1920, 1080), m.received + std::time::Duration::from_millis(ms));
        let start = at(0);
        assert_eq!(start.len(), 1);
        assert!(start[0].alpha < 0.05, "{}", start[0].alpha);
        assert!((start[0].shift.1 - 40.0 * 0.9).abs() < 5.0, "the offset at the start is about 40 px: {:?}", start[0].shift);
        let (mid, end) = (at(120), at(500));
        assert!(mid[0].alpha > start[0].alpha && mid[0].shift.1 < start[0].shift.1);
        assert_eq!((end[0].alpha, end[0].shift), (1.0, (0.0, 0.0)));
        // the rectangle of the layer is the place of the panel throughout, so the layer is not drawn again for the animation
        assert!(start[0].rect == mid[0].rect && mid[0].rect == end[0].rect);
        assert_eq!(start[0].osd, 1.0);
        assert!(animating(&m, m.received + std::time::Duration::from_millis(200)) && !animating(&m, m.received + std::time::Duration::from_millis(400)));
    }

    #[test]
    fn a_panel_that_fades_out_is_still_there_while_it_fades() {
        let text = ANIM.replace(r#""a":1,"anim":{"dx":0,"dy":40,"a0":0"#, r#""a":0,"anim":{"dx":0,"dy":-40,"a0":1"#);
        let m = parse(&text).unwrap();
        let first = to_display(&m, (1920, 1080), m.received);
        assert_eq!(first.len(), 1, "a panel on its way out is drawn");
        assert!(first[0].alpha > 0.9 && first[0].osd == 1.0);
        assert!(to_display(&m, (1920, 1080), m.received + std::time::Duration::from_millis(600)).is_empty());
    }

    #[test]
    fn a_panel_has_an_opacity_and_one_that_is_gone_is_not_drawn() {
        let m = parse(r#"{"v":1,"page":{"w":1920,"h":1080},"panels":[{"x":0,"y":0,"w":100,"h":100,"a":0.5},{"x":200,"y":0,"w":100,"h":100,"a":0},{"x":400,"y":0,"w":100,"h":100,"a":7}]}"#).unwrap();
        assert_eq!(m.panels.iter().map(|p| p.a).collect::<Vec<_>>(), vec![0.5, 0.0, 1.0]);
        let drawn = to_display(&m, (1920, 1080), m.received);
        assert_eq!(drawn.iter().map(|p| p.alpha).collect::<Vec<_>>(), vec![0.5, 1.0]);
        assert!(parse(r#"{"v":1,"page":{"w":1920,"h":1080},"panels":[{"x":0,"y":0,"w":9,"h":9,"a":"x"}]}"#).is_err());
    }

    #[test]
    fn the_page_source_comes_with_a_scrim_that_has_defaults() {
        let m = parse(r#"{"v":1,"page":{"w":1920,"h":1080},"source":"page","panels":[]}"#).unwrap();
        assert_eq!((m.source, m.scrim), (Source::Page, Scrim { rgb: [6.0, 7.0, 10.0], a: 0.78 }));
        let m = parse(r#"{"v":1,"page":{"w":1920,"h":1080},"source":"page","panels":[],"scrim":{"r":0,"a":2}}"#).unwrap();
        assert_eq!(m.scrim, Scrim { rgb: [0.0, 7.0, 10.0], a: 1.0 });
        assert!(parse(r#"{"v":1,"page":{"w":1920,"h":1080},"panels":[],"scrim":4}"#).is_err());
    }

    #[test]
    fn a_snapshot_request_or_drop_is_told_from_a_panels_message() {
        assert_eq!(parse_incoming(r#"{"v":1,"op":"snapshot","id":7}"#), Ok(Incoming::Snapshot(7)));
        assert_eq!(parse_incoming(r#"{"v":1,"op":"snapshot","id":0}"#), Ok(Incoming::Snapshot(0)));
        assert!(matches!(parse_incoming(GOOD), Ok(Incoming::Panels(_))));
        for (text, part) in [
            (r#"{"v":1,"op":"snapshot"}"#, "no id"),
            (r#"{"op":"snapshot","id":1}"#, "version"),
            (r#"{"v":1,"op":"blur","id":1}"#, "unknown op"),
            (r#"{"v":1,"op":"snapshot","id":-3}"#, "no id"),
        ] {
            assert!(parse_incoming(text).unwrap_err().contains(part), "{text}");
        }
    }

    #[test]
    fn the_look_is_overridden_field_by_field_and_clamped() {
        let m = parse(r#"{"v":1,"page":{"w":1920,"h":1080},"panels":[],"look":{"strength":90,"darken":3,"bezel":0,"frostEdge":20}}"#).unwrap();
        assert_eq!(m.source, Source::None);
        assert!(m.panels.is_empty());
        assert_eq!((m.look.strength, m.look.darken, m.look.bezel, m.look.frost_edge, m.look.dispersion), (90.0, 1.0, 1.0, 20.0, 0.12));
    }

    #[test]
    fn the_radius_is_limited_to_half_the_short_side_and_may_be_missing() {
        let m = parse(r#"{"v":1,"page":{"w":1920,"h":1080},"panels":[{"x":0,"y":0,"w":100,"h":40,"r":90},{"x":0,"y":0,"w":10,"h":10}]}"#).unwrap();
        assert_eq!((m.panels[0].r, m.panels[1].r), (20.0, 0.0));
    }

    #[test]
    fn wrong_messages_are_refused_with_a_reason() {
        for (text, part) in [
            ("nope", "not JSON"),
            (r#"{"page":{"w":1920,"h":1080},"panels":[]}"#, "no protocol version"),
            (r#"{"v":2,"page":{"w":1920,"h":1080},"panels":[]}"#, "version 2"),
            (r#"{"v":1,"panels":[]}"#, "no page size"),
            (r#"{"v":1,"page":{"w":10,"h":10},"panels":[]}"#, "too small"),
            (r#"{"v":1,"page":{"w":1920,"h":1080}}"#, "no panels list"),
            (r#"{"v":1,"page":{"w":1920,"h":1080},"source":"art","panels":[]}"#, "unknown source art"),
            (r#"{"v":1,"page":{"w":1920,"h":1080},"panels":[{"x":0,"y":0,"w":5}]}"#, "panel 0 has no h"),
            (r#"{"v":1,"page":{"w":1920,"h":1080},"panels":[{"x":0,"y":0,"w":0,"h":5}]}"#, "panel 0 has no size"),
            (r#"{"v":1,"page":{"w":1920,"h":1080},"panels":[{"x":"1","y":0,"w":5,"h":5}]}"#, "panel 0.x is not a number"),
            (r#"{"v":1,"page":{"w":1920,"h":1080},"panels":[{"x":1e9,"y":0,"w":5,"h":5}]}"#, "out of range"),
            (r#"{"v":1,"page":{"w":1920,"h":1080},"panels":[],"look":3}"#, "look is not an object"),
        ] {
            let e = parse(text).unwrap_err();
            assert!(e.contains(part), "{text}: {e}");
        }
        assert!(parse(&" ".repeat(MAX_BYTES + 1)).unwrap_err().contains("bytes"));
        let many = format!(r#"{{"v":1,"page":{{"w":1920,"h":1080}},"panels":[{}]}}"#, vec![r#"{"x":0,"y":0,"w":5,"h":5}"#; MAX_PANELS + 1].join(","));
        assert!(parse(&many).unwrap_err().contains("more than 16"));
    }

    #[test]
    fn panels_are_scaled_to_the_display_and_off_screen_ones_are_dropped() {
        let m = parse(r#"{"v":1,"page":{"w":1280,"h":720},"panels":[{"x":100,"y":50,"w":400,"h":200,"r":20},{"x":1300,"y":0,"w":50,"h":50}]}"#).unwrap();
        let panels = to_display(&m, (1920, 1080), m.received);
        assert_eq!(panels.len(), 1);
        assert_eq!(panels[0].rect, PanelPx { x: 150, y: 75, w: 600, h: 300, radius: 30.0 });
        // bevel 25 % of 200 = 50 page px = 75 display px
        assert!(near(panels[0].look.bezel, 75.0));
    }

    #[test]
    fn the_look_follows_the_size_of_the_panel_like_look_for_in_the_page() {
        let base = Look::default();
        let l = base.for_panel(400.0, 400.0);
        assert!(near(l.bezel, 100.0) && near(l.strength, 170.0 * 100.0 / 120.0) && near(l.frost_edge, 10.0) && l.frost == 2.0 && l.dispersion == 0.12);
        // a small panel: the frost at the edge never falls below the frost inside
        let small = base.for_panel(40.0, 200.0);
        assert!(near(small.bezel, 10.0) && near(small.frost_edge, 2.0));
        let big = base.for_panel(800.0, 800.0).scaled(1.5);
        assert!(near(big.bezel, 300.0) && near(big.strength, 170.0 * 200.0 / 120.0 * 1.5) && near(big.frost_edge, 30.0));
    }

    #[test]
    fn the_viewport_and_scissor_count_rows_from_the_top_and_are_clipped_to_the_display() {
        let p = PanelPx { x: 100, y: 80, w: 600, h: 300, radius: 28.0 };
        assert_eq!(p.viewport(), GlRect { x: 100, y: 80, w: 600, h: 300 });
        assert_eq!(p.scissor((1920, 1080), 2), Some(GlRect { x: 98, y: 78, w: 604, h: 304 }));
        let edge = PanelPx { x: -50, y: 1000, w: 200, h: 200, radius: 10.0 };
        assert_eq!(edge.scissor((1920, 1080), 2), Some(GlRect { x: 0, y: 998, w: 152, h: 82 }));
        let outside = PanelPx { x: 1920, y: 0, w: 10, h: 10, radius: 0.0 };
        assert_eq!(outside.scissor((1920, 1080), 0), None);
        assert_eq!(outside.scissor((1920, 1080), 2), Some(GlRect { x: 1918, y: 0, w: 2, h: 12 }));
    }

    #[test]
    fn the_video_is_fitted_inside_the_display() {
        let wide = contain_fit((3840.0, 1600.0), (1920.0, 1080.0));
        assert_eq!((wide.scale, wide.x, wide.y), (0.5, 0.0, 140.0));
        let narrow = contain_fit((1440.0, 1080.0), (1920.0, 1080.0));
        assert_eq!((narrow.scale, narrow.x, narrow.y), (1.0, 240.0, 0.0));
    }

    #[test]
    fn the_status_script_sets_the_state_and_dispatches_the_event() {
        let on = status_script(true, None, 7);
        assert!(on.starts_with("window.lumonGlass={active:true,reason:null,snapshot:7};"));
        assert!(on.contains("new CustomEvent(\"lumonglass\""));
        assert!(status_script(false, Some("a \"b\"\n"), 0).contains("reason:\"a \\\"b\\\"\\n\",snapshot:0}"));
    }
}
