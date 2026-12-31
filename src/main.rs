#![windows_subsystem = "windows"]
mod diagnostics;
#[cfg(windows)]
mod labels;
mod loudness;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
use macos::{apply_window_style, labels, set_topmost};
mod vorbis;
use loudness::{Leveler, Stamp};
use rand::seq::SliceRandom;
use rodio::{Decoder, OutputStream, Sink};
use slint::ComponentHandle;
use std::{
    cell::RefCell,
    fs::{self, File},
    io::BufReader,
    path::{Path, PathBuf},
    rc::Rc,
    time::{Duration, Instant},
};

slint::slint! {
import { Theme, StylePicker } from "src/styles.slint";
component KeyButton inherits Rectangle {
 in property <string> caption;
 in property <bool> primary;
 in property <bool> window-control;
 in property <bool> active: true;
 callback hit();
 // Only Next can keep the current track: right-click, or K while focused.
 in property <bool> kept;
 callback keep();
 accessible-role: button;
 accessible-label: caption;
 accessible-description: root.kept ? "Keeping this track" : "";
 accessible-action-default => { if active { hit(); } }
 property <bool> transport: root.height > 30px;
 property <bool> highlighted: touch.has-hover || focus.has-focus;
 property <color> ink: primary ? Theme.c.on-accent : Theme.c.ink;
 opacity: active ? 1 : 0.46;
 // Opacity applies per element, so a disabled key would show this shadow through its face.
 if Theme.momo && transport && root.active && !touch.pressed: Rectangle {
     y: 6px; width: root.width - 8px; height: 27px; border-radius: 14px;
     background: root.primary ? #d85f7c : #e5b9af;
 }
 // Agari: her horns hold Play between them; the other two keys are lift doors.
 // Player draws the door panel behind both, so a disabled Stop leaves no edge between them.
 property <color> rim: touch.pressed ? #bca6e0 : root.highlighted ? Theme.c.value : #f1e4ff;
 if Theme.agari && transport && root.primary: Image {width: 80px; height: 36px; source: @image-url("src/agari/horns-edge.svg"); colorize: root.rim;}
 if Theme.agari && transport && root.primary: Image {width: 80px; height: 36px; source: @image-url("src/agari/horns.svg");}
 if Theme.agari && transport && root.primary: Rectangle {
     y: 5px; width: 28px; height: 28px; border-radius: 14px; border-width: root.kept ? 2px : 1px; border-color: root.kept ? #ffd84a : root.rim;
     background: touch.pressed ? Theme.c.pressed : root.highlighted ? Theme.c.hot : Theme.c.accent;
 }
 if Theme.agari && transport && !root.primary: Rectangle {
     background: touch.pressed ? Theme.c.down : root.highlighted ? Theme.c.hover : transparent;
     Rectangle {
         x: 4px; y: 4px; width: 72px; height: 28px;
         border-width: 1px; border-color: root.highlighted ? Theme.c.value : #a08030;
     }
 }
 // Keep full-size hit targets even when the key faces are inset.
 Rectangle {
     property <length> inset: !root.transport ? (Theme.momo && root.window-control ? 2px : 0px) : Theme.mint ? 0px : Theme.amp ? 2px : 4px;
     width: root.width - 2 * inset; height: root.height - 2 * inset;
     y: Theme.momo && root.transport && !touch.pressed ? 3px : inset;
     border-radius: !root.transport ? Theme.radius : Theme.mint ? 0px : Theme.ivy || Theme.momo ? 14px : Theme.radius;
     background: Theme.agari && root.transport ? transparent
        : Theme.agari && root.window-control && !root.highlighted && !touch.pressed ? Theme.c.bar
        : Theme.momo && root.window-control && !root.highlighted && !touch.pressed ? Theme.c.base : root.primary
        ? (touch.pressed ? Theme.c.pressed : root.highlighted ? Theme.c.hot : Theme.c.accent)
        : (touch.pressed ? Theme.c.down : root.highlighted ? Theme.c.hover : Theme.c.key);
     border-width: Theme.agari && !root.transport && !root.window-control ? 1px : 0px; border-color: Theme.c.line;
     if root.transport && Theme.amp: Rectangle {
         y: 0; height: 1px; background: root.primary ? #ffdb90 : #676768;
     }
     if root.transport && Theme.amp: Rectangle {
         y: parent.height - 3px; height: 3px; background: #00000055;
     }
     if root.transport && Theme.ivy: Rectangle {
         width: parent.width - 4px; height: parent.height - 4px; border-radius: 12px;
         border-width: 1px; border-color: root.primary ? #a5894f : #779380;
     }
 }
 if root.height > 30px: Image {y: Theme.agari && root.primary ? 9px : 8px; width: 20px; height: 20px; colorize: root.ink; source: root.caption == "Play" ? @image-url("src/play.svg") : root.caption == "Next" ? @image-url("src/next.svg") : root.caption == "Stop" ? @image-url("src/stop.svg") : root.caption == "Playlist" ? @image-url("src/list.svg") : root.caption == "Collapse" ? @image-url("src/up.svg") : @image-url("src/settings.svg");}
 if root.kept && !Theme.agari: Image {x: Theme.ivy ? 54px : 57px; y: Theme.amp ? 10px : 11px; width: 14px; height: 14px; source: Theme.light ? @image-url("src/keep/pin.svg") : Theme.amp ? @image-url("src/keep/lamp.svg") : Theme.ivy ? @image-url("src/keep/leaf.svg") : Theme.momo ? @image-url("src/keep/heart.svg") : @image-url("src/keep/lock.svg");}
 // Agari wears a jewel on her forehead, between the horns, and a gold ring.
 if root.kept && Theme.agari: Image {x: 33px; y: 0px; width: 14px; height: 13px; source: @image-url("src/keep/jewel.svg");}
 if root.caption == "Reload": Image {width: 16px; height: 16px; colorize: root.ink; source: @image-url("src/reload.svg");}
 if root.height <= 30px && root.caption != "Reload": Text {text: root.caption; color: root.ink; font-weight: 600; horizontal-alignment: center; vertical-alignment: center;}
 focus := FocusScope {enabled: root.active && root.caption != "Playlist" && root.caption != "Settings" && root.caption != "Collapse"; key-pressed(e) => {
 if e.text == Key.Return || e.text == " " {root.hit();return accept;}
 if root.caption == "Next" && (e.text == "k" || e.text == "K") {if !e.repeat {root.keep();} return accept;} return reject;
 }}
 touch := TouchArea {enabled: root.active; mouse-cursor: pointer; clicked => {root.hit();}
 pointer-event(e) => {
 if root.caption == "Next" && e.kind == PointerEventKind.up && e.button == PointerEventButton.right
    && self.mouse-x >= 0 && self.mouse-x < self.width && self.mouse-y >= 0 && self.mouse-y < self.height {root.keep();}
 }}
}
component Rail inherits Rectangle {
 in property <float> val;
 in property <float> low;
 in property <float> high;
 callback adjust(float);
 width: 120px; height: 22px;
 property <length> pos: (root.width - 14px) * (val - low) / (high - low);
 function change(x: length) { adjust(round(clamp((x - 7px) / (root.width - 14px),0,1) * (high - low) + low)); }
 property <bool> highlighted: touch.has-hover || focus.has-focus;
 Rectangle {
     height: Theme.agari ? 2px : Theme.mint || Theme.momo ? 6px : Theme.amp ? 5px : 3px;
     border-radius: Theme.amp ? 0px : 3px; background: Theme.c.groove;
     Rectangle {x: 0; width: root.pos + 7px; border-radius: parent.border-radius; background: Theme.c.fill;}
     if Theme.amp: Rectangle {
         for tick in 19: Rectangle {x: (tick + 1) * 6px; width: 1px; background: Theme.c.base;}
     }
 }
 Rectangle {
     width: Theme.amp ? 8px : 14px; height: Theme.amp ? 16px : 14px;
     x: root.pos + (14px - self.width) / 2;
     border-radius: Theme.amp ? 1px : 7px;
     background: Theme.agari ? transparent : root.highlighted ? (Theme.light ? Theme.c.accent : #ffffff) : Theme.c.thumb;
     border-width: Theme.light || Theme.momo ? 2px : 0px;
     border-color: Theme.momo ? (root.highlighted ? Theme.c.value : Theme.c.fill) : Theme.c.accent;
     if Theme.momo: Rectangle {width: 5px; height: 5px; border-radius: 3px; background: Theme.c.accent;}
     if Theme.amp: Rectangle {width: 2px; height: 10px; background: #533001;}
     // The pendant below Agari's brooch.
     if Theme.agari: Image {width: 12px; height: 16px; source: @image-url("src/agari/diamond.svg"); colorize: root.highlighted ? #fff3c0 : Theme.c.thumb;}
     if Theme.agari: Image {width: 6px; height: 8px; source: @image-url("src/agari/diamond.svg"); colorize: Theme.c.base;}
     if Theme.ivy: Rectangle {width: 8px; height: 8px; border-radius: 4px; border-width: 1px; border-color: #a5894f;}
 }
 focus := FocusScope { key-pressed(e) => {
 if e.text == Key.LeftArrow || e.text == Key.DownArrow {root.adjust(max(root.low,root.val - 1));return accept;}
 if e.text == Key.RightArrow || e.text == Key.UpArrow {root.adjust(min(root.high,root.val + 1));return accept;} return reject;
 }}
 touch := TouchArea {mouse-cursor: pointer;
 pointer-event(e) => {if e.kind == PointerEventKind.down && e.button == PointerEventButton.left {focus.focus();root.change(self.mouse-x);}}
 moved => {if self.pressed {root.change(self.mouse-x);}}
 scroll-event(e) => {root.adjust(clamp(root.val + (e.delta-y > 0px ? 1 : -1),root.low,root.high)); return accept;}
 }
}
component Switch inherits Rectangle {
 in property <string> name;
 in property <bool> on;
 callback toggle();
 width: 224px;
 accessible-role: checkbox;
 accessible-label: name;
 accessible-checked: on;
 accessible-action-default => {root.toggle();}
 Text {x: 0; text: root.name; color: Theme.c.text; font-weight: Theme.weight; vertical-alignment: center;}
 Rectangle {x: 192px; width: 32px; height: 17px; border-radius: Theme.amp ? 2px : 9px;
 background: root.on ? Theme.c.accent : Theme.c.off;
 border-width: 1px; border-color: touch.has-hover || focus.has-focus ? Theme.c.value : transparent;
 Rectangle {x: root.on ? 17px : 3px; width: 12px; height: 12px; border-radius: Theme.amp ? 1px : 6px; background: root.on ? Theme.c.on-accent : white;}
 }
 focus := FocusScope {key-pressed(e) => {if e.text == " " || e.text == Key.Return {root.toggle();return accept;} return reject;}}
 touch := TouchArea {mouse-cursor: pointer; clicked => {root.toggle();}}
}
export component Player inherits Window {
 title: "Loop Music Player";
 icon: @image-url("assets/agari.png");
 no-frame: true; preferred-width: 244px; preferred-height: panel-height; background: Theme.c.base;
 default-font-size: 12px;
 property <length> panel-height: (panel == 1 ? 260px : panel == 2 ? 282px : 64px) + (warning == "" ? 0px : 18px);
 in-out property <string> skin <=> Theme.name;
 pure callback label(string, float, bool, float) -> image;
 in-out property <string> folder;
 pure callback basename(string) -> string;
 property <bool> refreshed;
 Timer {running: root.refreshed; interval: 1200ms; triggered => {root.refreshed = false;}}
 in-out property <string> track: "Stopped";
 in-out property <string> warning;
 in-out property <int> minutes;
 in-out property <int> tenths;
 in-out property <float> level;
 in-out property <bool> playing;
 in-out property <bool> pinned;
 // Never saved: a new launch and a stop both start without it.
 in-out property <bool> kept;
 callback toggle-keep();
 callback toggle-pin();
 in-out property <bool> even;
 pure callback full-title(string,float) -> image;
 property <image> title-image: root.playing ? root.full-title(root.track,1px / 1phx) : root.label(root.track == "Stopped" ? "Loop Music Player" : root.track,174,true,1px / 1phx);
 property <length> title-width: title-image.width * 1phx;
 out property <float> travel: max(0,(title-width - 174px) / 1px);
 in-out property <int> scroll-pixels;
 // Track rows show more text than the title bar, so their copy of the scrolling title stops earlier.
 // The rows reach to the scroll bar, or to the end of the search field when there is none.
 property <length> row-width: root.limit > 0 ? 220px : 227px;
 property <length> row-text: root.row-width - 14px;
 property <length> row-scroll: min(root.scroll-pixels, max(0,round((title-width - row-text) / 1phx))) * 1phx;
 callback pulse();
 Timer {interval: 16ms; running: root.playing; triggered => {root.pulse();}}
 callback choose(); callback start(); callback halt(); callback save();
 in-out property <int> panel;
 in-out property <[string]> songs;
 property <int> offset;
 property <int> limit: max(0,songs.length - 6);
 callback pick(string); callback filter(string); callback refresh();
 callback resize-panel(float);
 callback shift(float,float);
 callback minimize(); callback close-player();
 function set-time(n: int) {minutes = clamp(n,1,1440); save();}
 Rectangle {x: 2px; y: 2px; width: 240px; height: parent.height - 4px; background: Theme.c.base; clip: true; border-radius: 6px;
 Rectangle {y: 0; height: 24px; background: Theme.c.bar;
 if Theme.agari: Image {x: 0; y: 0; width: 18px; height: 24px; source: root.playing ? @image-url("src/agari/eye-on.svg") : @image-url("src/agari/eye.svg");}
 if !Theme.agari: Image {x: 1px; width: 16px; height: 16px; source: Theme.momo ? @image-url("src/blossom.svg") : @image-url("assets/loop.png");}
 if root.playing && !Theme.agari: Rectangle {x: 13px; y: 16px; width: 5px; height: 5px; border-radius: 3px; background: Theme.momo ? Theme.c.value : Theme.c.accent; border-width: 1px; border-color: Theme.c.bar;}
 Rectangle {x: 18px; width: 174px; height: 22px; clip: true;
 Image {x: -root.scroll-pixels * 1phx; width: root.title-width; height: 22px; source: root.title-image; colorize: Theme.c.title;}
 }
 TouchArea {x: 0; width: 194px; moved => {if self.pressed {root.shift((self.mouse-x - self.pressed-x)/1phx,(self.mouse-y - self.pressed-y)/1phx);}}}
 KeyButton {x: 194px; width: 23px; window-control: true; caption: "−"; hit => {root.minimize();}}
 KeyButton {x: 217px; width: 23px; window-control: true; caption: "×"; hit => {root.close-player();}}
 if Theme.agari: Rectangle {y: 23px; height: 1px; background: Theme.c.frame;}
 }
 if Theme.agari: Rectangle {x: 80px; y: 24px; width: 160px; height: 36px; background: @linear-gradient(90deg, #211738, #40316b, #211738);}
 KeyButton {x: 0; y: 24px; width: 80px; height: 36px; primary: true; caption: root.playing ? "Next" : "Play"; kept: root.kept; keep => {root.toggle-keep();} hit => {if root.folder == "" {root.choose();} else {root.start();}}}
 KeyButton {x: 80px; y: 24px; width: 80px; height: 36px; active: root.playing; caption: "Stop"; hit => {root.halt();}}
 KeyButton {x: 160px; y: 24px; width: 80px; height: 36px; caption: root.panel == 0 ? "Playlist" : root.panel == 1 ? "Settings" : "Collapse"; hit => {root.panel = mod(root.panel + 1,3); if root.panel == 1 {root.offset = 0;root.refresh();} root.resize-panel(root.panel-height / 1px);}}

  if panel == 1: Rectangle {y: 60px; height: 196px;
 Rectangle {x: 7px; y: 6px; width: 226px; height: 28px; border-radius: Theme.mint ? 5px : Theme.radius; background: Theme.c.field;
 Text {x: 9px; text: field.text == "" ? "Search tracks" : ""; color: Theme.c.muted; vertical-alignment: center;}
 field := TextInput {x: 9px; width: 174px; single-line: true; color: Theme.c.title; vertical-alignment: center;
 edited => {root.offset = 0; root.filter(self.text);}}
 Text {x: 184px; width: 36px; text: root.songs.length; color: Theme.momo || Theme.agari ? Theme.c.value : Theme.c.accent; horizontal-alignment: right; vertical-alignment: center;}
 }
 if !Theme.agari && root.songs.length == 0: Text {x: 12px; y: 53px; text: "No matching tracks"; color: Theme.c.muted;}
 // Agari centers the closed eye and the notice under it in the empty list.
 if Theme.agari && root.songs.length == 0: Image {x: 84px; y: 76px; width: 72px; height: 52px; source: @image-url("src/agari/eye-shut.svg");}
 if Theme.agari && root.songs.length == 0: Text {x: 0; y: 136px; width: 240px; text: "No matching tracks"; color: Theme.c.muted; horizontal-alignment: center;}
 for item[i] in min(6,root.songs.length): Rectangle {
 x: 6px; y: 39px + self.index * 25px; width: root.row-width; height: 25px; border-radius: Theme.mint ? 4px : Theme.radius;
 property <int> index: i;
 property <string> name: root.songs[root.offset + index];
 property <bool> current: root.playing && name == root.track;
 // Momo's button hover is as dark as its accent, so its rows use a paler pink.
 background: current ? (row.has-hover ? Theme.c.hot : Theme.c.accent) : row.has-hover ? (Theme.momo ? #ffdce0 : Theme.c.hover) : transparent;
 if (Theme.amp || Theme.light) && !current && !row.has-hover: Rectangle {x: 10px; y: 24px; width: root.row-text; height: 1px; background: Theme.amp ? #272728 : #dfe2e6;}
 Rectangle {x: 10px; width: root.row-text; height: 22px; clip: true;
 property <bool> moving: parent.current;
 property <string> text: parent.name;
 Image {x: parent.moving ? -root.row-scroll : 0px; width: parent.moving ? root.title-width : root.row-text; height: 22px; source: parent.moving ? root.title-image : root.label(parent.text,root.row-text / 1px,Theme.mint,1px / 1phx); colorize: parent.moving ? Theme.c.on-accent : Theme.c.text;}
 }
 row := TouchArea {mouse-cursor: pointer; clicked => {root.pick(parent.name);}
 scroll-event(e) => {root.offset=clamp(root.offset + (e.delta-y > 0px ? -1 : 1),0,root.limit); return accept;}}
 }
 if root.limit > 0: Rectangle {x: 227px; y: 39px; width: 12px; height: 150px;
 property <length> thumb: max(18px,150px * 6 / root.songs.length);
 Rectangle {width: 4px; height: parent.thumb; border-radius: 2px; background: Theme.mint ? #658594 : Theme.c.off; y: (150px - self.height) * root.offset / max(1,root.limit);}
 TouchArea {mouse-cursor: pointer;
 function seek() {root.offset=clamp(round((self.mouse-y - parent.thumb / 2) / (150px - parent.thumb) * root.limit),0,root.limit);}
 pointer-event(e) => {if e.kind == PointerEventKind.down && e.button == PointerEventButton.left {self.seek();}}
 moved => {if self.pressed {self.seek();}}}
 }
 }
 if panel == 2: Rectangle {y: 60px; height: 218px;
 KeyButton {x: 7px; y: 5px; width: 57px; height: 22px; caption: "Folder"; hit => {root.choose();}}
 Image {x: 69px; y: 5px; width: 132px; height: 22px; colorize: Theme.c.muted; source: root.label(root.folder == "" ? "Choose folder" : root.basename(root.folder),132,false,1px / 1phx);}
 TouchArea {x: 69px; y: 5px; width: 132px; height: 22px; mouse-cursor: pointer; clicked => {root.choose();}}
 KeyButton {x: 205px; y: 5px; width: 28px; height: 22px; caption: "Reload"; active: root.folder != ""; primary: root.refreshed; hit => {root.refresh(); root.refreshed = true;}}
 for name[i] in ["Interval","Crossfade","Volume"]: Text {x: 8px; y: 31px + i * 26px; height: 22px; text: name; color: Theme.c.text; font-weight: Theme.weight; vertical-alignment: center;}
 KeyButton {x: 70px; y: 31px; width: 28px; height: 22px; caption: "-"; hit => {root.set-time(root.minutes - 1);}}
 Rectangle {x: 100px; y: 31px; width: 60px; height: 22px; background: Theme.c.field; border-width: 1px; border-color: entry.has-focus ? Theme.c.accent : Theme.c.line;
 entry := TextInput {color: Theme.c.title; horizontal-alignment: center; vertical-alignment: center; single-line: true; input-type: number; text: root.minutes;
 accepted => {root.set-time(self.text.to-float());self.text = root.minutes;}
 changed has-focus => {if !self.has-focus {root.set-time(self.text.to-float()); self.text = root.minutes;}}
 }
 }
 property <int> current: root.minutes; changed current => {entry.text = root.minutes;}
 KeyButton {x: 162px; y: 31px; width: 28px; height: 22px; caption: "+"; hit => {root.set-time(root.minutes + 1);}}
 Rail {x: 70px; y: 57px; low: 0; high: 50; val: root.tenths; adjust(v) => {root.tenths = v; root.save();}}
 Rail {x: 70px; y: 83px; low: 0; high: 100; val: root.level; adjust(v) => {root.level = v; root.save();}}
 Rectangle {x: 8px; y: 110px; height: 1px; width: 224px; background: Theme.c.line;}
 Switch {x: 8px; y: 114px; height: 26px; name: "Always on top"; on: root.pinned; toggle => {root.toggle-pin();}}
 Switch {x: 8px; y: 140px; height: 24px; name: "Even volume"; on: root.even; toggle => {root.even = !root.even; root.save();}}
 Text {x: 8px; y: 166px; height: 22px; text: "Style"; color: Theme.c.text; font-weight: Theme.weight; vertical-alignment: center;}
 StylePicker {x: 45px; y: 166px; width: 188px; height: 46px;
     selected(name) => {root.skin = name; root.save();}
 }
 for val[i] in ["min",root.tenths / 10 + " s",round(root.level) + "%"]: Text {x: 191px; y: 31px + i * 26px; width: 41px; height: 22px; text: val; font-weight: Theme.mint ? 400 : 700; color: Theme.c.value; horizontal-alignment: right; vertical-alignment: center;}
 }
 if warning != "": Text {x: 6px; y: parent.height - 17px; color: Theme.c.warning; text: root.warning;}
 }
 // A 2px frame whose outer edge lies outside the window, so that whatever corner
 // radius DWM clips to, only the frame color reaches the edge.
 Rectangle {x: -4px; y: -4px; width: parent.width + 8px; height: parent.height + 8px; border-radius: 12px; border-width: 6px; border-color: Theme.c.frame;}
}
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Settings {
    folder: String,
    minutes: i32,
    tenths: i32,
    level: f32,
    #[serde(default)]
    always_on_top: bool,
    // Off for settings saved before this existed, on for a new user.
    #[serde(default)]
    even_volume: bool,
    #[serde(default = "default_style")]
    style: String,
}
fn default_style() -> String {
    "Mint".into()
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            folder: String::new(),
            minutes: 10,
            tenths: 30,
            level: 50.,
            always_on_top: false,
            even_volume: true,
            style: default_style(),
        }
    }
}
fn settings_path() -> PathBuf {
    #[cfg(windows)]
    let base = PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default());
    #[cfg(target_os = "macos")]
    let base = std::env::home_dir()
        .expect("missing home directory")
        .join("Library/Application Support");
    base.join("LoopMusicPlayer/settings.json")
}
fn loudness_path() -> PathBuf {
    if cfg!(test) {
        return "target/test-loudness/loudness.json".into();
    }
    settings_path().with_file_name("loudness.json")
}
fn save(ui: &Player) -> std::io::Result<()> {
    let p = settings_path();
    fs::create_dir_all(p.parent().unwrap())?;
    let tmp = p.with_extension("tmp");
    fs::write(
        &tmp,
        serde_json::to_vec(&Settings {
            folder: ui.get_folder().to_string(),
            minutes: ui.get_minutes(),
            tenths: fade_tenths(ui.get_tenths()),
            level: ui.get_level(),
            always_on_top: ui.get_pinned(),
            even_volume: ui.get_even(),
            style: ui.get_skin().to_string(),
        })?,
    )?;
    fs::rename(tmp, p)
}
fn scan(dir: &Path) -> Vec<PathBuf> {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            #[cfg(target_os = "macos")]
            if p.file_name()
                .is_some_and(|name| name.as_encoded_bytes().starts_with(b"._"))
            {
                return false;
            }
            p.is_file()
                && p.extension().is_some_and(|e| {
                    e.eq_ignore_ascii_case("mp3")
                        || e.eq_ignore_ascii_case("wav")
                        || e.eq_ignore_ascii_case("ogg")
                })
        })
        .collect()
}
fn shuffle(paths: &mut [PathBuf], last: Option<&PathBuf>) {
    paths.shuffle(&mut rand::thread_rng());
    if paths.len() > 1 && paths.last() == last {
        let n = paths.len();
        paths.swap(0, n - 1);
    }
}
type Track = Box<dyn rodio::Source<Item = i16> + Send>;
fn open_source(path: &Path) -> Option<Track> {
    if path.extension()?.eq_ignore_ascii_case("ogg") {
        return Some(Box::new(vorbis::Vorbis::open(path)?));
    }
    Some(Box::new(
        Decoder::new_looped(BufReader::new(File::open(path).ok()?)).ok()?,
    ))
}
fn folder_name(path: &str) -> slint::SharedString {
    Path::new(path)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(path)
        .into()
}

#[derive(Default)]
struct Queue {
    available: Vec<PathBuf>,
    pending: Vec<PathBuf>,
    // The round after this one, once `peek` had to look that far.
    round: Vec<PathBuf>,
    played: std::collections::HashSet<PathBuf>,
    current: Option<PathBuf>,
}
impl Queue {
    fn refresh(&mut self, paths: Vec<PathBuf>) {
        // Retain history even if a file disappears and returns in the same round.
        self.pending = paths
            .iter()
            .filter(|p| !self.played.contains(*p))
            .cloned()
            .collect();
        self.pending.shuffle(&mut rand::thread_rng());
        self.available = paths;
        self.round.clear();
    }
    fn shuffled(&self) -> Vec<PathBuf> {
        let mut round = self.available.clone();
        shuffle(&mut round, self.current.as_ref());
        round
    }
    /// What `next` will return, unless another track is picked or the folder is reloaded.
    fn peek(&mut self) -> Option<&PathBuf> {
        if self.pending.is_empty() && self.round.is_empty() && self.can_switch() {
            self.round = self.shuffled();
        }
        self.pending.last().or(self.round.last())
    }
    fn next(&mut self) -> Option<PathBuf> {
        if self.pending.is_empty() {
            self.played.clear();
            self.pending = std::mem::take(&mut self.round);
            if self.pending.is_empty() {
                self.pending = self.shuffled();
            }
        }
        self.pending.pop()
    }
    fn mark(&mut self, path: PathBuf) {
        self.pending.retain(|p| p != &path);
        self.round.clear();
        self.played.insert(path.clone());
        self.current = Some(path);
    }
    fn can_switch(&self) -> bool {
        self.available.len() > 1
            || self.available.first() != self.current.as_ref() && !self.available.is_empty()
    }
}

/// How much the volume of one track is changed to even it out.
struct Level {
    path: PathBuf,
    stamp: Stamp,
    from: f32,
    to: f32,
    since: Instant,
}
impl Level {
    fn new(path: PathBuf, stamp: Stamp, gain: f32) -> Self {
        Self {
            path,
            stamp,
            from: gain,
            to: gain,
            since: Instant::now(),
        }
    }
    fn now(&self) -> f32 {
        self.from * (self.to / self.from).powf(self.since.elapsed().as_secs_f32().min(1.))
    }
    /// Moves to another gain within a second.
    fn aim(&mut self, gain: f32) {
        if gain != self.to {
            self.from = self.now();
            self.to = gain;
            self.since = Instant::now();
        }
    }
}
/// A track that starts once its loudness is known, or after `PATIENCE` without.
struct Waiting {
    path: PathBuf,
    stamp: Stamp,
    track: Track,
    sink: Sink,
    since: Instant,
}
const PATIENCE: Duration = Duration::from_secs(1);

struct Playback {
    trace: Option<diagnostics::Trace>,
    current: Sink,
    old: Option<(Sink, Level)>,
    level: Level,
    waiting: Option<Waiting>,
    leveler: Option<Leveler>,
    output: (OutputStream, rodio::OutputStreamHandle),
    queue: Queue,
    started: Instant,
    // Where the interval began, in seconds since the track started.
    since: f32,
    fade: f32,
}
fn interval_over(t: f32, since: f32, minutes: i32, kept: bool) -> bool {
    !kept && t - since >= minutes as f32 * 60.
}
fn halt(state: &mut Option<Playback>, ui: &Player) {
    state.take();
    ui.set_scroll_pixels(0);
    ui.set_playing(false);
    ui.set_kept(false);
    ui.set_track("Stopped".into());
}
fn fade_tenths(value: i32) -> i32 {
    value.clamp(0, 50)
}
fn gain(elapsed: f32, fade: f32) -> f32 {
    if fade == 0. {
        return 1.;
    }
    (elapsed / fade).min(1.)
}
fn scroll_position(seconds: f32, travel: f32, scale: f32) -> i32 {
    if travel <= 0. {
        return 0;
    }
    let phase = seconds % (1.5 + travel / 24. + 1.5);
    (((phase - 1.5) * 24.).clamp(0., travel) * scale).round() as i32
}
impl Playback {
    fn advance(state: &mut Option<Self>, ui: &Player) -> Result<(), String> {
        Self::play(state, ui, None)
    }
    fn play(state: &mut Option<Self>, ui: &Player, selected: Option<&str>) -> Result<(), String> {
        let mut initial = Queue::default();
        if state.is_none() {
            initial.refresh(scan(Path::new(ui.get_folder().as_str())));
        }
        let queue = match state.as_mut() {
            Some(p) => &mut p.queue,
            None => &mut initial,
        };
        let (path, track) = if let Some(name) = selected {
            let path = queue
                .available
                .iter()
                .find(|p| p.file_name().is_some_and(|f| f == name))
                .ok_or("Track not found")?
                .clone();
            let track = open_source(&path).ok_or("Cannot play track")?;
            (path, track)
        } else {
            if queue.available.is_empty() && queue.current.is_some() {
                return Ok(());
            }
            loop {
                let path = queue.next().ok_or("No playable MP3/WAV/OGG")?;
                if let Some(track) = open_source(&path) {
                    break (path, track);
                }
                queue.available.retain(|p| p != &path);
            }
        };
        queue.mark(path.clone());
        let queue = std::mem::take(queue);

        let stamp = Stamp::of(&path);
        let p = match state {
            Some(p) => p,
            None => {
                let output = OutputStream::try_default().map_err(|e| e.to_string())?;
                ui.set_scroll_pixels(0);
                ui.set_track(path.file_name().unwrap().to_string_lossy().as_ref().into());
                state.insert(Self {
                    trace: None,
                    current: Sink::new_idle().0,
                    old: None,
                    level: Level::new(path.clone(), stamp, 1.),
                    waiting: None,
                    leveler: None,
                    output,
                    queue: Queue::default(),
                    started: Instant::now(),
                    since: 0.,
                    fade: 0.,
                })
            }
        };
        p.queue = queue;
        p.waiting = Some(Waiting {
            sink: Sink::try_new(&p.output.1).map_err(|e| e.to_string())?,
            path,
            stamp,
            track,
            since: Instant::now(),
        });
        ui.set_playing(true);
        if let Some(l) = &mut p.leveler {
            l.forget_if_changed(&p.waiting.as_ref().unwrap().path, stamp);
        }
        p.even_out(ui);
        Ok(())
    }
    /// Measures the track that needs it most and starts the waiting one when it is ready.
    fn even_out(&mut self, ui: &Player) {
        if ui.get_even() {
            let l = self
                .leveler
                .get_or_insert_with(|| Leveler::new(loudness_path()));
            l.poll();
            let wanted = match &self.waiting {
                Some(w) => Some(&w.path),
                None if !l.tried(&self.level.path) => Some(&self.level.path),
                None => self.queue.peek(),
            };
            if let Some(path) = wanted.filter(|p| !l.tried(p)) {
                l.request(path);
            }
        } else {
            self.leveler = None;
        }
        let gain = |path: &Path, stamp| match &self.leveler {
            Some(l) => l.gain(path, stamp),
            None => Some(1.),
        };
        for level in std::iter::once(&mut self.level).chain(self.old.as_mut().map(|o| &mut o.1)) {
            if let Some(gain) = gain(&level.path, level.stamp) {
                level.aim(gain);
            }
        }
        if let Some(w) = &self.waiting {
            let gain = gain(&w.path, w.stamp);
            if gain.is_some() || w.since.elapsed() >= PATIENCE {
                self.begin(ui, gain.unwrap_or(1.));
            }
        }
    }
    fn begin(&mut self, ui: &Player, even: f32) {
        let Some(w) = self.waiting.take() else { return };
        self.fade = fade_tenths(ui.get_tenths()) as f32 / 10.;
        w.sink
            .set_volume(gain(0., self.fade) * ui.get_level() / 100. * even);
        ui.set_scroll_pixels(0);
        ui.set_track(
            w.path
                .file_name()
                .unwrap()
                .to_string_lossy()
                .as_ref()
                .into(),
        );
        self.trace = diagnostics::Trace::attach(&w.sink, w.track);
        let old = std::mem::replace(&mut self.current, w.sink);
        let level = std::mem::replace(&mut self.level, Level::new(w.path, w.stamp, even));
        self.old = if self.fade == 0. {
            old.set_volume(0.);
            old.stop();
            None
        } else {
            // Nothing is left of a track that ended by itself.
            Some((old, level)).filter(|(sink, _)| !sink.empty())
        };
        self.started = Instant::now();
        self.since = 0.;
    }
    /// Keeps the current track until switched off, which starts a new interval.
    fn toggle_keep(&mut self, ui: &Player) {
        self.since = self.started.elapsed().as_secs_f32();
        ui.set_kept(!ui.get_kept());
    }
    fn tick(&mut self, ui: &Player) -> bool {
        self.even_out(ui);
        let t = self.started.elapsed().as_secs_f32();
        let pixels = scroll_position(t, ui.get_travel(), ui.window().scale_factor());
        if ui.get_scroll_pixels() != pixels {
            ui.set_scroll_pixels(pixels);
        }
        let x = gain(t, self.fade);
        let volume = ui.get_level() / 100.;
        self.current.set_volume(x * volume * self.level.now());
        if let Some((old, level)) = &self.old {
            old.set_volume((1. - x) * volume * level.now());
        }
        if x >= 1. {
            self.old = None;
        }
        if let Some(trace) = self.trace.as_mut() {
            trace.report(&self.current, self.old.as_ref().map(|o| &o.0), t);
        }
        // A switch is already on its way.
        if self.waiting.is_some() {
            return false;
        }
        self.current.empty()
            || (self.queue.can_switch()
                && interval_over(t, self.since, ui.get_minutes(), ui.get_kept()))
    }
}
// DWM clips the outer corners. Keep the frameless window unchanged if unsupported.
#[cfg(windows)]
fn apply_window_style(window: &slint::Window) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::Graphics::Dwm::*;
    let provider = window.window_handle();
    let Ok(handle) = provider.window_handle() else {
        return;
    };
    let RawWindowHandle::Win32(win) = handle.as_raw() else {
        return;
    };
    // Set both icon sizes after winit has created the native window.
    // Shared module resources remain valid for the lifetime of the process.
    if let Some(module) = win.hinstance {
        use windows_sys::Win32::UI::WindowsAndMessaging::*;
        unsafe {
            for (kind, metric) in [(ICON_BIG, SM_CXICON), (ICON_SMALL, SM_CXSMICON)] {
                let size = GetSystemMetrics(metric);
                let icon = LoadImageW(
                    module.get() as _,
                    1usize as _,
                    IMAGE_ICON,
                    size,
                    size,
                    LR_SHARED,
                );
                if !icon.is_null() {
                    SendMessageW(
                        win.hwnd.get() as _,
                        WM_SETICON,
                        kind as usize,
                        icon as isize,
                    );
                }
            }
        }
    }
    let preference = DWMWCP_ROUND;
    // SAFETY: the borrowed HWND and the preference remain live for this synchronous call.
    let result = unsafe {
        // DWM's own 1px line would cover the frame, and its corner lets the desktop
        // shine through. The Slint frame already reaches the edge.
        let edge = DWMWA_COLOR_NONE;
        DwmSetWindowAttribute(
            win.hwnd.get() as _,
            DWMWA_BORDER_COLOR as u32,
            std::ptr::from_ref(&edge).cast(),
            std::mem::size_of_val(&edge) as u32,
        );
        DwmSetWindowAttribute(
            win.hwnd.get() as _,
            DWMWA_WINDOW_CORNER_PREFERENCE as u32,
            std::ptr::from_ref(&preference).cast(),
            std::mem::size_of_val(&preference) as u32,
        )
    };
    if result < 0 {
        eprintln!("DWM corner preference unavailable ({result:#x})");
    }
}
#[cfg(windows)]
fn set_topmost(window: &slint::Window, enabled: bool) -> bool {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    let provider = window.window_handle();
    let Ok(handle) = provider.window_handle() else {
        return false;
    };
    let RawWindowHandle::Win32(win) = handle.as_raw() else {
        return false;
    };
    let order = if enabled {
        HWND_TOPMOST
    } else {
        HWND_NOTOPMOST
    };
    // SAFETY: the UI thread owns the borrowed HWND. Change only the Z order.
    unsafe {
        SetWindowPos(
            win.hwnd.get() as _,
            order,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
        ) != 0
    }
}

fn initialize_window(weak: slint::Weak<Player>) {
    let Some(ui) = weak.upgrade() else { return };
    #[cfg(windows)]
    apply_window_style(ui.window());
    // On macOS winit may process the first timer before resumed creates
    // the native window. Restore pinning only once the view is attached.
    #[cfg(target_os = "macos")]
    if !apply_window_style(ui.window()) {
        slint::Timer::single_shot(Duration::from_millis(16), move || {
            initialize_window(weak);
        });
        return;
    }
    if ui.get_pinned() && !set_topmost(ui.window(), true) {
        ui.set_pinned(false);
        ui.set_warning("Window order unavailable".into());
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    slint::BackendSelector::new()
        .backend_name("winit".into())
        .renderer_name("software".into())
        .select()?;
    let ui = Player::new()?;
    ui.on_label(labels::label);
    ui.on_full_title(labels::full_title);
    let s: Settings = fs::read(settings_path())
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    ui.set_panel(if s.folder.is_empty() { 2 } else { 0 });
    ui.set_folder(s.folder.into());
    ui.set_pinned(s.always_on_top);
    ui.set_even(s.even_volume);
    ui.set_skin(s.style.into());
    ui.on_toggle_pin({
        let w = ui.as_weak();
        move || {
            let ui = w.unwrap();
            let next = !ui.get_pinned();
            if set_topmost(ui.window(), next) {
                ui.set_pinned(next);
                ui.invoke_save();
            } else {
                ui.set_warning("Window order unavailable".into());
            }
        }
    });
    ui.on_close_player(|| {
        let _ = slint::quit_event_loop();
    });
    ui.on_minimize({
        let w = ui.as_weak();
        move || w.unwrap().window().set_minimized(true)
    });
    ui.on_resize_panel({
        let w = ui.as_weak();
        move |height| {
            let ui = w.unwrap();
            let window = ui.window();
            let height = (height * window.scale_factor()).round() as u32;
            // Resize only the bottom edge, even when the panel extends past the taskbar.
            window.set_size(slint::PhysicalSize::new(window.size().width, height));
        }
    });
    ui.on_shift({
        let w = ui.as_weak();
        move |x, y| {
            let ui = w.unwrap();
            let p = ui.window().position();
            ui.window().set_position(slint::PhysicalPosition::new(
                p.x + x.round() as i32,
                p.y + y.round() as i32,
            ));
        }
    });
    ui.set_minutes(s.minutes.clamp(1, 1440));
    ui.set_tenths(fade_tenths(s.tenths));
    ui.set_level(s.level.clamp(0., 100.));
    let state = Rc::new(RefCell::new(None::<Playback>));
    ui.on_basename(|path| folder_name(path.as_str()));
    let playback = state.clone();
    let files = Rc::new(RefCell::new(Vec::<String>::new()));
    ui.on_refresh({
        let w = ui.as_weak();
        let files = files.clone();
        let state = state.clone();
        move || {
            let ui = w.unwrap();
            let paths = scan(Path::new(ui.get_folder().as_str()));
            let mut names: Vec<_> = paths
                .iter()
                .filter_map(|p| Some(p.file_name()?.to_str()?.to_owned()))
                .collect();
            if let Some(p) = state.borrow_mut().as_mut() {
                p.queue.refresh(paths);
            }
            names.sort_by_cached_key(|s| s.to_lowercase());
            *files.borrow_mut() = names;
            ui.invoke_filter("".into());
        }
    });
    ui.on_filter({
        let w = ui.as_weak();
        move |query| {
            let query = query.to_lowercase();
            let matches: Vec<slint::SharedString> = files
                .borrow()
                .iter()
                .filter(|s| s.to_lowercase().contains(&query))
                .map(|s| s.as_str().into())
                .collect();
            w.unwrap()
                .set_songs(slint::ModelRc::new(slint::VecModel::from(matches)));
        }
    });
    ui.on_pick({
        let w = ui.as_weak();
        let state = state.clone();
        move |name| {
            let ui = w.unwrap();
            let result = Playback::play(&mut state.borrow_mut(), &ui, Some(name.as_str()));
            if let Err(msg) = result {
                if state.borrow().is_none() {
                    ui.invoke_halt();
                }
                ui.set_warning(msg.into());
            } else {
                ui.set_warning("".into());
            }
        }
    });
    ui.on_halt({
        let w = ui.as_weak();
        move || halt(&mut playback.borrow_mut(), &w.unwrap())
    });
    ui.on_toggle_keep({
        let w = ui.as_weak();
        let state = state.clone();
        move || {
            if let Some(p) = state.borrow_mut().as_mut() {
                p.toggle_keep(&w.unwrap());
            }
        }
    });
    ui.on_save({
        let w = ui.as_weak();
        move || {
            let ui = w.unwrap();
            ui.set_warning(if save(&ui).is_ok() {
                "".into()
            } else {
                "Could not save settings".into()
            });
        }
    });
    ui.on_choose({
        let w = ui.as_weak();
        move || {
            let ui = w.unwrap();
            if let Some(p) = rfd::FileDialog::new()
                .set_directory(ui.get_folder().as_str())
                .pick_folder()
            {
                ui.invoke_halt();
                ui.set_folder(p.to_string_lossy().as_ref().into());
                ui.invoke_save();
            }
        }
    });
    let playback = state.clone();
    ui.on_start({
        let w = ui.as_weak();
        move || {
            let ui = w.unwrap();
            let result = Playback::advance(&mut playback.borrow_mut(), &ui);
            if let Err(e) = result {
                ui.invoke_halt();
                ui.set_track(e.into());
            }
        }
    });

    ui.on_pulse({
        let w = ui.as_weak();
        move || {
            let ui = w.unwrap();
            let next = state.borrow_mut().as_mut().is_some_and(|p| p.tick(&ui));
            if next {
                ui.invoke_start();
            }
        }
    });
    let weak = ui.as_weak();
    slint::Timer::single_shot(Duration::from_millis(50), move || {
        initialize_window(weak);
    });
    ui.run()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn folder_label_keeps_only_name() {
        assert_eq!(folder_name("D:/Music/春のそよ風/").as_str(), "春のそよ風");
        #[cfg(windows)]
        assert_eq!(folder_name("D:/").as_str(), "D:/");
        #[cfg(target_os = "macos")]
        assert_eq!(folder_name("/").as_str(), "/");
    }
    #[test]
    fn reload_preserves_round() {
        let mut q = Queue::default();
        let paths = |names: &str| names.split_whitespace().map(PathBuf::from).collect();
        q.refresh(paths("A B C"));
        q.mark("A".into());
        q.mark("B".into());
        q.refresh(paths("B D"));
        q.refresh(paths("A B D"));
        assert_eq!(q.next(), Some("D".into()));
        q.mark("D".into());
        assert_ne!(q.next(), Some("D".into()));
    }
    #[test]
    fn empty_reload_keeps_current() {
        let mut q = Queue::default();
        q.mark("A".into());
        q.refresh(vec![]);
        assert!(!q.can_switch());
        assert_eq!(q.current.as_deref(), Some(Path::new("A")));
        q.refresh(vec!["B".into()]);
        assert!(q.can_switch());
        assert_eq!(q.next(), Some("B".into()));
    }
    #[test]
    fn peek_tells_what_comes_next() {
        let paths = |n: usize| (0..n).map(|i| PathBuf::from(i.to_string())).collect();
        let mut q = Queue::default();
        q.refresh(paths(4));
        let mut round = std::collections::HashSet::new();
        for i in 0..400 {
            let expected = q.peek().unwrap().clone();
            assert_eq!(q.peek(), Some(&expected));
            let next = q.next().unwrap();
            assert_eq!(next, expected);
            assert_ne!(Some(&next), q.current.as_ref());
            q.mark(next.clone());
            // Every round still plays each track once.
            round.insert(next);
            if i % 4 == 3 {
                assert_eq!(round.len(), 4);
                round.clear();
            }
        }
        // Having peeked at the next round, a pick cannot be repeated and a reload keeps history.
        for _ in 0..50 {
            let next = q.peek().unwrap().clone();
            q.mark(next.clone());
            assert_ne!(q.peek(), Some(&next));
            while !q.pending.is_empty() {
                let n = q.next().unwrap();
                q.mark(n);
            }
            q.peek();
            q.refresh(paths(4));
            assert!(q.pending.is_empty() && q.round.is_empty());
        }
        q.refresh(paths(1));
        q.mark("0".into());
        assert_eq!(q.peek(), None);
    }
    #[test]
    fn level_moves_within_a_second() {
        let mut level = Level::new("a".into(), Stamp::default(), 1.);
        assert_eq!(level.now(), 1.);
        level.aim(0.25);
        level.since -= Duration::from_millis(500);
        assert!((level.now() - 0.5).abs() < 0.01);
        // Turning around midway starts from where it is.
        level.aim(1.);
        assert!((level.now() - 0.5).abs() < 0.01);
        level.since -= Duration::from_secs(1);
        assert_eq!(level.now(), 1.);
    }
    #[test]
    fn marquee_timing() {
        assert_eq!(scroll_position(4., 0., 1.), 0);
        assert_eq!(scroll_position(1.5, 48., 1.), 0);
        assert_eq!(scroll_position(2.5, 48., 1.), 24);
        assert_eq!(scroll_position(3.5, 48., 1.), 48);
        assert_eq!(scroll_position(4.9, 48., 2.), 96);
        assert_eq!(scroll_position(5., 48., 1.), 0);
    }
    #[test]
    fn keeping_stops_the_interval() {
        // Not kept: switches when the interval ends.
        assert!(!interval_over(599., 0., 10, false));
        assert!(interval_over(600., 0., 10, false));
        // Kept: never switches, however long it has been.
        assert!(!interval_over(600., 60., 10, true));
        assert!(!interval_over(7. * 86400., 60., 10, true));
        // Released two hours in: a whole interval starts there.
        assert!(!interval_over(7200., 7200., 10, false));
        assert!(!interval_over(7799., 7200., 10, false));
        assert!(interval_over(7800., 7200., 10, false));
    }
    struct Headless;
    impl slint::platform::Platform for Headless {
        fn create_window_adapter(
            &self,
        ) -> Result<Rc<dyn slint::platform::WindowAdapter>, slint::PlatformError> {
            Ok(slint::platform::software_renderer::MinimalSoftwareWindow::new(Default::default()))
        }
    }
    #[test]
    fn next_button_keeps_on_right_click_or_k() {
        use slint::platform::{PointerEventButton as Button, WindowEvent as Event};
        slint::platform::set_platform(Box::new(Headless)).unwrap();
        let ui = Player::new().unwrap();
        let log = Rc::new(RefCell::new(String::new()));
        ui.on_start({
            let log = log.clone();
            move || log.borrow_mut().push('n')
        });
        ui.on_halt({
            let log = log.clone();
            move || log.borrow_mut().push('s')
        });
        ui.on_toggle_keep({
            let log = log.clone();
            move || log.borrow_mut().push('k')
        });
        ui.set_folder("music".into());
        ui.show().unwrap();
        ui.window().set_size(slint::LogicalSize::new(244., 64.));
        let send = |event| ui.window().dispatch_event(event);
        let click = |button, x, release_x| {
            let at = |x| slint::LogicalPosition::new(x, 42.);
            send(Event::PointerMoved { position: at(x) });
            send(Event::PointerPressed {
                position: at(x),
                button,
            });
            send(Event::PointerMoved {
                position: at(release_x),
            });
            send(Event::PointerReleased {
                position: at(release_x),
                button,
            });
        };
        let key = |text: &str| {
            send(Event::KeyPressed { text: text.into() });
            send(Event::KeyReleased { text: text.into() });
        };
        let took = || log.borrow_mut().split_off(0);
        // Stopped: only the left button acts.
        click(Button::Right, 42., 42.);
        click(Button::Left, 42., 42.);
        assert_eq!(took(), "n");
        ui.set_playing(true);
        click(Button::Right, 42., 42.);
        click(Button::Left, 42., 42.);
        click(Button::Middle, 42., 42.);
        assert_eq!(took(), "kn");
        // Dragging off the button cancels, and the other buttons ignore a right click.
        click(Button::Right, 42., 130.);
        click(Button::Right, 122., 122.);
        click(Button::Right, 202., 202.);
        assert_eq!(took(), "");
        // Tab goes to the window buttons first, then to Next and Stop.
        send(Event::WindowActiveChanged(true));
        let mut order = String::new();
        for _ in 0..4 {
            key("\t");
            key("k");
            key(" ");
            order += &took();
            order.push('|');
        }
        assert_eq!(order, "||kn|s|");
        assert_eq!(ui.window().size(), slint::PhysicalSize::new(244, 64));
    }
    #[test]
    fn linear_fade() {
        assert_eq!(fade_tenths(599), 50);
        assert_eq!(fade_tenths(-1), 0);
        assert_eq!(gain(0., 0.), 1.);
        assert_eq!(gain(2.5, 5.), 0.5);
        assert_eq!(gain(5., 5.), 1.);
        assert_eq!(gain(0., 3.), 0.);
        assert_eq!(gain(1.5, 3.), 0.5);
        assert_eq!(gain(4., 3.), 1.);
    }
    #[test]
    fn shuffle_preserves_set_and_avoids_repeat() {
        let mut list = vec![PathBuf::from("a"), PathBuf::from("b"), PathBuf::from("c")];
        let expected = list.clone();
        for _ in 0..100 {
            let last = list[0].clone();
            shuffle(&mut list, Some(&last));
            assert_ne!(list.last(), Some(&last));
            let mut sorted = list.clone();
            sorted.sort();
            assert_eq!(sorted, expected);
        }
    }
    #[test]
    fn settings_roundtrip() {
        let mut s = Settings::default();
        assert!(!s.always_on_top);
        let legacy: Settings =
            serde_json::from_str(r#"{"folder":"D:/Music","minutes":7,"tenths":12,"level":22}"#)
                .unwrap();
        assert!(!legacy.always_on_top);
        assert_eq!(legacy.minutes, 7);
        assert_eq!(legacy.style, "Mint");
        assert!(!legacy.even_volume && s.even_volume);
        s.always_on_top = true;
        s.folder = "D:/音楽".into();
        for style in ["Mint", "Light", "Amp", "Ivy", "Momo", "Agari"] {
            s.style = style.into();
            let result: Settings =
                serde_json::from_slice(&serde_json::to_vec(&s).unwrap()).unwrap();
            assert_eq!(result.style, style);
        }
        let result: Settings = serde_json::from_slice(&serde_json::to_vec(&s).unwrap()).unwrap();
        assert!(result.always_on_top && result.even_volume);
        assert_eq!(result.folder, s.folder);
        assert_eq!(result.tenths, 30);
        assert_eq!(result.minutes, 10);
        assert_eq!(result.level, 50.);
    }
    #[test]
    fn wav_rewinds() {
        let mut data=b"RIFF\x28\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x40\x1f\0\0\x80\x3e\0\0\x02\0\x10\0data\x04\0\0\0".to_vec();
        data.extend([1, 0, 2, 0]);
        let d = Decoder::new_looped(std::io::Cursor::new(data)).unwrap();
        assert_eq!(d.take(6).collect::<Vec<_>>(), [1, 2, 1, 2, 1, 2]);
    }
    #[test]
    #[ignore = "requires audio and two MP3 fixtures in target/tones"]
    fn playback_smoke() {
        // macOS requires winit on the main thread, but libtest runs on a worker.
        #[cfg(target_os = "macos")]
        slint::platform::set_platform(Box::new(Headless)).unwrap();
        #[cfg(windows)]
        slint::BackendSelector::new()
            .backend_name("winit".into())
            .renderer_name("software".into())
            .select()
            .unwrap();
        let ui = Player::new().unwrap();
        ui.on_label(labels::label);
        ui.on_full_title(labels::full_title);
        ui.set_level(4.);
        ui.set_minutes(1);
        ui.set_tenths(10);
        ui.set_folder("target/tones".into());
        ui.show().unwrap();
        let mut state = None;
        for i in 0..2 {
            Playback::advance(&mut state, &ui).unwrap();
            let p = state.as_mut().unwrap();
            assert_eq!(p.old.is_some(), i == 1);
            println!("track {}", ui.get_track());
            let track = ui.get_track();
            let styles = ["Mint", "Light", "Amp", "Ivy", "Momo", "Agari"];
            let frames_per_style = 180 / styles.len();
            for frame in 0..180 {
                if frame % frames_per_style == 0 {
                    ui.set_skin(styles[frame / frames_per_style].into());
                    assert_eq!(ui.get_track(), track);
                    assert!(ui.get_playing());
                }
                slint::platform::update_timers_and_animations();
                assert!(!p.tick(&ui));
                std::thread::sleep(Duration::from_millis(20));
            }
            assert!(p.old.is_none());
            assert!(p.current.get_pos() > Duration::from_secs(1));
            p.started -= Duration::from_secs(60);
            assert!(p.tick(&ui));
        }
        Playback::play(&mut state, &ui, Some("short.mp3")).unwrap();
        assert_eq!(ui.get_track().as_str(), "short.mp3");
        let p = state.as_mut().unwrap();
        assert!(p.old.is_some());
        assert!(!p.tick(&ui));
        p.started -= Duration::from_secs(61);
        assert!(p.tick(&ui));
        Playback::advance(&mut state, &ui).unwrap();
        assert_eq!(ui.get_track().as_str(), "long.mp3");
        ui.set_tenths(0);
        Playback::advance(&mut state, &ui).unwrap();
        let p = state.as_ref().unwrap();
        assert!(p.old.is_none());
        assert_eq!(p.current.volume(), ui.get_level() / 100.);
        ui.set_tenths(50);
        Playback::advance(&mut state, &ui).unwrap();
        let p = state.as_mut().unwrap();
        assert_eq!(p.fade, 5.);
        assert_eq!(p.current.volume(), 0.);
        p.started -= Duration::from_millis(2500);
        p.tick(&ui);
        assert!((p.current.volume() - 0.02).abs() < 0.001);
        assert!((p.old.as_ref().unwrap().0.volume() - 0.02).abs() < 0.001);
        p.started -= Duration::from_millis(2500);
        p.tick(&ui);
        assert!(p.old.is_none());
        // Keep the track: the interval passes without a switch.
        let minutes = |n: u64| Duration::from_secs(60 * n);
        p.toggle_keep(&ui);
        assert!(ui.get_kept());
        p.started -= minutes(300);
        assert!(!p.tick(&ui));
        // Next and the list still switch, and the new track is kept as well.
        let track = ui.get_track();
        Playback::advance(&mut state, &ui).unwrap();
        assert_ne!(ui.get_track(), track);
        let p = state.as_mut().unwrap();
        p.started -= minutes(300);
        assert!(ui.get_kept() && !p.tick(&ui));
        Playback::play(&mut state, &ui, Some("short.mp3")).unwrap();
        let p = state.as_mut().unwrap();
        p.started -= minutes(300);
        assert!(ui.get_kept() && !p.tick(&ui));
        // Releasing starts a whole interval from that moment.
        p.toggle_keep(&ui);
        assert!(!ui.get_kept() && !p.tick(&ui));
        p.started -= Duration::from_secs(58);
        assert!(!p.tick(&ui));
        p.started -= Duration::from_secs(2);
        assert!(p.tick(&ui));
        // Stopping releases it, so the next start switches as usual.
        p.toggle_keep(&ui);
        halt(&mut state, &ui);
        assert!(!ui.get_kept() && !ui.get_playing() && state.is_none());
        Playback::advance(&mut state, &ui).unwrap();
        let p = state.as_mut().unwrap();
        assert!(!p.tick(&ui));
        p.started -= minutes(1);
        assert!(p.tick(&ui));
        ui.hide().unwrap();
    }
    /// Notes the longest pause between two samples being fetched for the sound card.
    struct Probe {
        track: Track,
        last: Instant,
        worst: std::sync::Arc<std::sync::Mutex<Duration>>,
    }
    impl Iterator for Probe {
        type Item = i16;
        fn next(&mut self) -> Option<i16> {
            let sample = self.track.next();
            let now = Instant::now();
            let gap = now - std::mem::replace(&mut self.last, now);
            if gap > Duration::from_millis(1) {
                let mut worst = self.worst.lock().unwrap();
                *worst = gap.max(*worst);
            }
            sample
        }
    }
    impl rodio::Source for Probe {
        fn current_frame_len(&self) -> Option<usize> {
            self.track.current_frame_len()
        }
        fn channels(&self) -> u16 {
            self.track.channels()
        }
        fn sample_rate(&self) -> u32 {
            self.track.sample_rate()
        }
        fn total_duration(&self) -> Option<Duration> {
            None
        }
    }
    #[test]
    #[ignore = "requires audio and LOUDNESS_TEST_DIR"]
    fn measuring_leaves_no_gaps() {
        let mut files = scan(Path::new(&std::env::var_os("LOUDNESS_TEST_DIR").unwrap()));
        files.sort();
        let store = Path::new("target/test-loudness/gaps/loudness.json");
        let (_stream, handle) = OutputStream::try_default().unwrap();
        for extension in ["mp3", "ogg", "wav"] {
            let path = files.iter().find(|p| p.extension().unwrap() == extension);
            let worst = std::sync::Arc::new(std::sync::Mutex::new(Duration::ZERO));
            let sink = Sink::try_new(&handle).unwrap();
            sink.set_volume(0.002);
            sink.append(Probe {
                track: open_source(path.unwrap()).unwrap(),
                last: Instant::now(),
                worst: worst.clone(),
            });
            std::thread::sleep(Duration::from_millis(500));
            let mut measured = 0;
            let mut gaps = vec![];
            for busy in [false, true] {
                *worst.lock().unwrap() = Duration::ZERO;
                let start = Instant::now();
                while start.elapsed() < Duration::from_secs(5) {
                    if !busy {
                        std::thread::sleep(Duration::from_millis(5));
                        continue;
                    }
                    // Everything from scratch, over and over.
                    let _ = fs::remove_file(store);
                    let mut l = Leveler::new(store.into());
                    for file in &files {
                        l.request(file);
                        while !l.tried(file) && start.elapsed() < Duration::from_secs(5) {
                            std::thread::sleep(Duration::from_millis(1));
                            l.poll();
                        }
                        measured += 1;
                    }
                }
                gaps.push(*worst.lock().unwrap());
            }
            println!(
                "{extension}: longest gap {:?} idle, {:?} while measuring {measured} tracks",
                gaps[0], gaps[1]
            );
            assert!(gaps[1] < Duration::from_millis(40));
        }
    }
    #[test]
    #[ignore = "requires audio; plays quiet tones"]
    fn even_volume_playback() {
        slint::platform::set_platform(Box::new(Headless)).unwrap();
        let root = Path::new("target/test-loudness");
        let dir = root.join("playback");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let _ = fs::remove_file(loudness_path());
        // 8-bit mono WAV, a square wave. The slow one takes well over a second to measure.
        let wav = |name: &str, rate: u32, top: u8, frames: u32| {
            let mut b = b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0".to_vec();
            b[4..8].copy_from_slice(&(36 + frames).to_le_bytes());
            b.extend(rate.to_le_bytes());
            b.extend(rate.to_le_bytes());
            b.extend(b"\x01\0\x08\0data");
            b.extend(frames.to_le_bytes());
            b.extend((0..frames).map(|i| if i % 40 < 20 { 128 + top } else { 128 - top }));
            fs::write(dir.join(name), b).unwrap();
        };
        wav("a.wav", 16000, 100, 32000);
        wav("b.wav", 16000, 4, 32000);
        wav("slow.wav", 16000, 100, 150_000_000);
        let ui = Player::new().unwrap();
        ui.set_folder(dir.to_str().unwrap().into());
        ui.set_level(1.);
        ui.set_minutes(1);
        ui.set_even(true);
        let mut state = None;
        let volume = |s: &Option<Playback>| s.as_ref().unwrap().current.volume() * 100.;
        // Ticks until `done`, returning the time taken and the largest step in volume.
        let run = |s: &mut Option<Playback>, done: &dyn Fn(&Playback) -> bool| {
            let start = Instant::now();
            let mut last = s.as_ref().unwrap().current.volume();
            let mut step = 1f32;
            loop {
                let p = s.as_mut().unwrap();
                p.tick(&ui);
                if done(p) {
                    return (start.elapsed(), step);
                }
                let v = p.current.volume();
                step = step.max((v / last).max(last / v));
                last = v;
                assert!(start.elapsed() < Duration::from_secs(60));
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        // The first track is announced at once and starts when measured.
        while ui.get_track() != "a.wav" {
            halt(&mut state, &ui);
            Playback::advance(&mut state, &ui).unwrap();
        }
        assert!(ui.get_playing());
        let (time, _) = run(&mut state, &|p| p.waiting.is_none());
        println!("first track after {time:?}, volume {}", volume(&state));
        assert!(time < Duration::from_millis(500));
        let loud = volume(&state);
        assert!(loud < 0.3);
        // Picking measures while the old track plays on.
        Playback::play(&mut state, &ui, Some("b.wav")).unwrap();
        assert_eq!(ui.get_track(), "a.wav");
        let (time, _) = run(&mut state, &|p| p.waiting.is_none());
        println!("picked track after {time:?}, volume {}", volume(&state));
        assert_eq!(ui.get_track(), "b.wav");
        assert!(volume(&state) > 1.);
        // Both are known now, so changing is immediate.
        Playback::play(&mut state, &ui, Some("a.wav")).unwrap();
        assert_eq!(ui.get_track(), "a.wav");
        assert_eq!(volume(&state), loud);
        // The third track is measured in advance, and it is the one that comes next.
        let p = state.as_mut().unwrap();
        assert_eq!(p.queue.peek().unwrap().file_name().unwrap(), "slow.wav");
        // Off and on again takes a second each way.
        ui.set_even(false);
        let (time, step) = run(&mut state, &|p| p.current.volume() == 0.01);
        println!("off in {time:?}, largest step {step}");
        assert!(time > Duration::from_millis(900) && time < Duration::from_millis(1500));
        assert!(step < 1.2);
        assert!(state.as_ref().unwrap().leveler.is_none());
        ui.set_even(true);
        let (time, step) = run(&mut state, &|p| p.current.volume() * 100. == loud);
        println!("on in {time:?}, largest step {step}");
        assert!(time > Duration::from_millis(900) && step < 1.2);
        // Too slow: given up on when another track is picked, and never started.
        Playback::play(&mut state, &ui, Some("slow.wav")).unwrap();
        run(&mut state, &|p| {
            p.waiting.as_ref().unwrap().since.elapsed().as_millis() > 300
        });
        Playback::play(&mut state, &ui, Some("b.wav")).unwrap();
        run(&mut state, &|p| p.waiting.is_none());
        assert_eq!(ui.get_track(), "b.wav");
        // Too slow: starts after a second as it is, and moves once measured.
        Playback::play(&mut state, &ui, Some("slow.wav")).unwrap();
        let (time, _) = run(&mut state, &|p| p.waiting.is_none());
        println!("slow track after {time:?}, volume {}", volume(&state));
        assert!(time >= Duration::from_millis(990) && time < Duration::from_millis(1200));
        assert!((volume(&state) - 1.).abs() < 0.001);
        let (time, step) = run(&mut state, &|p| {
            p.level.to < 1. && p.current.volume() * 100. == p.level.to
        });
        println!(
            "measured and adjusted after {time:?}, largest step {step}, volume {}",
            volume(&state)
        );
        assert!(step < 1.2);
        assert!((volume(&state) - loud).abs() < 0.01);
        // Stopping while a track waits leaves nothing behind.
        fs::remove_file(loudness_path()).unwrap();
        halt(&mut state, &ui);
        Playback::play(&mut state, &ui, None).unwrap();
        halt(&mut state, &ui);
        assert!(state.is_none() && !ui.get_playing());
        let _ = fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod decode_probe {
    use super::*;
    use rodio::Source;
    #[test]
    #[ignore = "set LOOP_TEST_FILE to a local audio file with at least one second of audio"]
    fn decode_two_passes() {
        let path = std::env::var_os("LOOP_TEST_FILE").unwrap();
        let open = || BufReader::new(File::open(&path).unwrap());
        let d = Decoder::new(open()).unwrap();
        let hz = d.sample_rate() as usize * d.channels() as usize;
        let mut count = 0usize;
        let mut quiet = 0;
        let mut leading = 0;
        let mut longest = 0;
        let mut peak = 0;
        let mut energy = 0.;
        for x in d {
            count += 1;
            peak = peak.max(x.unsigned_abs());
            energy += (x as f64 / 32768.).powi(2);
            if x.unsigned_abs() <= 32 {
                quiet += 1;
                if quiet == count {
                    leading = quiet;
                }
                longest = longest.max(quiet);
            } else {
                quiet = 0;
            }
        }
        println!("samples={count} samples_per_second={hz} peak={peak} rms_db={} head={} tail={} max_quiet={}",10.*(energy/count as f64).log10(),leading as f64/hz as f64,quiet as f64/hz as f64,longest as f64/hz as f64);
        assert!(count >= hz && peak > 32);
        let mut stream = Decoder::new_looped(open()).unwrap();
        for _ in 0..2 {
            let mut n = 0;
            for expected in Decoder::new(open()).unwrap() {
                assert_eq!(stream.next(), Some(expected));
                n += 1;
            }
            assert_eq!(n, count);
        }
    }
}
