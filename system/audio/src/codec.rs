//! The chip behind the controller that makes sound out of numbers. It describes
//! itself as a graph of widgets; we look for ways from a converter (DAC) to the
//! pins that lead to something one can hear. Numbers are those of the High
//! Definition Audio specification, chapter 7.
use alloc::{vec, vec::Vec};

/// The connection to one codec
pub trait Link {
    /// Send a command, which is a verb with its payload, to a node. A codec that
    /// does not answer says 0 to everything.
    fn ask(&mut self, node: u32, command: u32) -> u32;
    /// Wait a few milliseconds.
    fn rest(&mut self);
}

// Commands
const PARAMETER: u32 = 0xF0000;
const CONNECTIONS: u32 = 0xF0200;
const SELECT_CONNECTION: u32 = 0x70100;
const SET_POWER: u32 = 0x70500;
const POWER: u32 = 0xF0500;
const SET_STREAM: u32 = 0x70600;
const SET_PIN: u32 = 0x70700;
const SET_UNSOLICITED: u32 = 0x70800;
const MEASURE_PIN: u32 = 0x70900;
const PIN_SENSE: u32 = 0xF0900;
const SET_EAPD: u32 = 0x70C00;
const CONFIGURATION: u32 = 0xF1C00;
const SET_FORMAT: u32 = 0x20000;
const SET_AMPLIFIER: u32 = 0x30000;
// Payload of SET_AMPLIFIER: which one, for left and right, silent
const OF_OUTPUT: u32 = 0xB000;
const OF_INPUT: u32 = 0x7000;
const MUTE: u32 = 0x80;
// Parameters
const CHILDREN: u32 = 0x04;
const GROUP_TYPE: u32 = 0x05;
const WIDGET: u32 = 0x09;
const FORMATS: u32 = 0x0A;
const PIN: u32 = 0x0C;
const INPUT_AMPLIFIER: u32 = 0x0D;
const LIST_LENGTH: u32 = 0x0E;
const OUTPUT_AMPLIFIER: u32 = 0x12;
// Bits of WIDGET, which has the type in bits 20 to 23
const HAS_INPUT_AMPLIFIER: u32 = 1 << 1;
const HAS_OUTPUT_AMPLIFIER: u32 = 1 << 2;
const OWN_AMPLIFIERS: u32 = 1 << 3;
const OWN_FORMATS: u32 = 1 << 4;
const CAN_REPORT: u32 = 1 << 7;
const HAS_LIST: u32 = 1 << 8;
const IS_DIGITAL: u32 = 1 << 9;
const HAS_POWER: u32 = 1 << 10;
// Types of widgets
const DAC: u32 = 0;
const MIXER: u32 = 2;
const SELECTOR: u32 = 3;
const PIN_WIDGET: u32 = 4;
// Bits of PIN
const NEEDS_TRIGGER: u32 = 1 << 1;
const CAN_DETECT: u32 = 1 << 2;
const CAN_DRIVE_HEADPHONES: u32 = 1 << 3;
const IS_OUTPUT: u32 = 1 << 4;
const HAS_EAPD: u32 = 1 << 16;

/// The number of the stream from the controller that the DACs listen to. 0 is
/// for none.
pub const STREAM: u32 = 1;
/// Widgets in a codec. Real ones have less than 100.
const MAX_WIDGETS: u32 = 256;

#[derive(Default)]
struct Widget {
    caps: u32,
    /// Nodes it can get its sound from
    inputs: Vec<u32>,
}
impl Widget {
    fn kind(&self) -> u32 {
        self.caps >> 20 & 15
    }
    fn is_digital(&self) -> bool {
        self.caps & IS_DIGITAL != 0
    }
}

/// What the controller has to send
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Format {
    pub rate: u64,
    /// Samples in 32 bits, of which the codec uses the upper ones
    pub wide: bool,
    /// The same for the hardware
    pub code: u32,
}

/// From a bit mask of what all the DACs can do
pub fn format(supported: u32) -> Format {
    // (bit, rate, code): multiples and fractions of 48 or 44.1 kHz
    const RATES: [(u32, u64, u32); 5] =
        [(6, 48_000, 0), (5, 44_100, 0x4000), (8, 96_000, 0x0800), (10, 192_000, 0x1800), (4, 32_000, 0x0A00)];
    // (bit, code)
    const SIZES: [(u32, u32); 4] = [(17, 1), (19, 3), (18, 2), (20, 4)];
    let has = |bit: u32| supported >> bit & 1 != 0;
    // Every codec should have the first of each.
    let (_, rate, rate_code) = *RATES.iter().find(|r| has(r.0)).unwrap_or(&RATES[0]);
    let (_, size) = *SIZES.iter().find(|s| has(s.0)).unwrap_or(&SIZES[0]);
    Format { rate, wide: size != 1, code: rate_code | size << 4 | 1 }
}

struct Output {
    pin: u32,
    headphones: bool,
    /// The pin knows whether something is plugged in.
    detects: bool,
    caps: u32,
}

pub struct Codec {
    outputs: Vec<Output>,
    pub format: Format,
}

/// Which outputs to use, from (is for headphones, can detect, is plugged in).
/// Plugged headphones silence everything else, and only if there is nothing else
/// do we play to headphones that seem not to be there.
pub fn choose(outputs: &[(bool, bool, bool)]) -> Vec<bool> {
    let plugged = |o: &(bool, bool, bool)| o.0 && o.1 && o.2;
    let absent = |o: &(bool, bool, bool)| o.0 && o.1 && !o.2;
    if outputs.iter().any(plugged) {
        return outputs.iter().map(plugged).collect();
    }
    let only_absent = outputs.iter().all(absent);
    outputs.iter().map(|o| only_absent || !absent(o)).collect()
}

/// Nodes below `parent`: the first one and how many
fn children(link: &mut impl Link, parent: u32) -> (u32, u32) {
    let r = link.ask(parent, PARAMETER | CHILDREN);
    let (first, count) = (r >> 16 & 0xFF, r & 0xFF);
    (first, count.min(MAX_WIDGETS - first))
}

fn connections(link: &mut impl Link, node: u32) -> Vec<u32> {
    let length = link.ask(node, PARAMETER | LIST_LENGTH);
    let (bits, count) = (if length & 0x80 != 0 { 16 } else { 8 }, length & 0x7F);
    let mut out: Vec<u32> = Vec::new();
    let mut word = 0;
    for i in 0..count {
        // An answer has as many entries as fit into 32 bits.
        let place = i % (32 / bits);
        if place == 0 {
            word = link.ask(node, CONNECTIONS | i);
        }
        let entry = word >> (place * bits) & ((1 << bits) - 1);
        let (is_range, to) = (entry >> (bits - 1) != 0, entry & ((1 << (bits - 1)) - 1));
        match out.last() {
            Some(&from) if is_range && to > from && to < MAX_WIDGETS => out.extend(from + 1..=to),
            _ => out.push(to),
        }
    }
    out.truncate(MAX_WIDGETS as usize);
    out
}

/// For each widget, which of its inputs is the shortest way to a DAC
fn routes(first: u32, widgets: &[Widget]) -> Vec<Option<usize>> {
    let mut distance: Vec<u32> = widgets
        .iter()
        .map(|w| if w.kind() == DAC && !w.is_digital() { 0 } else { u32::MAX })
        .collect();
    let mut next = vec![None; widgets.len()];
    loop {
        let mut changed = false;
        for (w, widget) in widgets.iter().enumerate() {
            if widget.is_digital() || !matches!(widget.kind(), MIXER | SELECTOR | PIN_WIDGET) {
                continue;
            }
            for (i, input) in widget.inputs.iter().enumerate() {
                let Some(from) = input.checked_sub(first).map(|i| i as usize).filter(|&i| i < widgets.len()) else { continue };
                if widgets[from].kind() != PIN_WIDGET && distance[from] < distance[w] - 1 {
                    (distance[w], next[w], changed) = (distance[from] + 1, Some(i), true);
                }
            }
        }
        if !changed {
            return next;
        }
    }
}

impl Codec {
    /// Set the codec up to play `STREAM`. None if it has no output that leads
    /// anywhere, or only digital ones. Nothing is heard before `route`.
    pub fn new(link: &mut impl Link) -> Option<Self> {
        let (first, count) = children(link, 0);
        (first..first + count).find_map(|group| Self::from_group(link, group))
    }

    fn from_group(link: &mut impl Link, group: u32) -> Option<Self> {
        const AUDIO: u32 = 1;
        if link.ask(group, PARAMETER | GROUP_TYPE) & 0xFF != AUDIO {
            return None;
        }
        power_up(link, group);
        let (first, count) = children(link, group);
        let mut widgets = Vec::new();
        for node in first..first + count {
            let caps = link.ask(node, PARAMETER | WIDGET);
            let inputs = if caps & HAS_LIST != 0 { connections(link, node) } else { Vec::new() };
            widgets.push(Widget { caps, inputs });
        }
        let next = routes(first, &widgets);
        // What a widget says about its amplifiers and formats, or else the group
        let own = |link: &mut dyn FnMut(u32, u32) -> u32, node: u32, has_own: bool, parameter: u32| {
            match if has_own { link(node, PARAMETER | parameter) } else { 0 } {
                0 => link(group, PARAMETER | parameter),
                own => own,
            }
        };

        let mut outputs = Vec::new();
        let mut supported = !0;
        let mut dacs = Vec::new();
        for (w, widget) in widgets.iter().enumerate() {
            let pin = first + w as u32;
            if widget.kind() != PIN_WIDGET || next[w].is_none() {
                continue;
            }
            let caps = link.ask(pin, PARAMETER | PIN);
            let configuration = link.ask(pin, CONFIGURATION);
            // 0: line out, 1: speaker, 2: headphones
            let (connection, device) = (configuration >> 30, configuration >> 20 & 15);
            const NOTHING: u32 = 1;
            const SOLDERED: u32 = 2;
            if caps & IS_OUTPUT == 0 || connection == NOTHING || device > 2 {
                continue;
            }
            let detects = caps & CAN_DETECT != 0 && connection != SOLDERED && configuration >> 8 & 1 == 0;
            outputs.push(Output { pin, headphones: device == 2, detects, caps });
            if detects && widget.caps & CAN_REPORT != 0 {
                link.ask(pin, SET_UNSOLICITED | 0x80 | 1);
            }

            // Open the way, from the pin to the DAC.
            let mut at = w;
            loop {
                let (node, widget) = (first + at as u32, &widgets[at]);
                let (caps, kind) = (widget.caps, widget.kind());
                if caps & HAS_POWER != 0 {
                    power_up(link, node);
                }
                let has_own = caps & OWN_AMPLIFIERS != 0;
                // Neither louder nor softer: the step that the codec calls 0 dB
                let neutral = |amplifier: u32| (amplifier & 0x7F).min(amplifier >> 8 & 0x7F);
                if caps & HAS_OUTPUT_AMPLIFIER != 0 {
                    let amplifier = own(&mut |n, c| link.ask(n, c), node, has_own, OUTPUT_AMPLIFIER);
                    link.ask(node, SET_AMPLIFIER | OF_OUTPUT | neutral(amplifier));
                }
                let Some(input) = next[at] else {
                    // The DAC, which several pins may share
                    if !dacs.contains(&node) {
                        dacs.push(node);
                        supported &= own(&mut |n, c| link.ask(n, c), node, caps & OWN_FORMATS != 0, FORMATS);
                    }
                    break;
                };
                if kind != MIXER && widget.inputs.len() > 1 {
                    link.ask(node, SELECT_CONNECTION | input as u32);
                }
                // That of a pin is for recording.
                if caps & HAS_INPUT_AMPLIFIER != 0 && kind != PIN_WIDGET {
                    let amplifier = own(&mut |n, c| link.ask(n, c), node, has_own, INPUT_AMPLIFIER);
                    for i in 0..widget.inputs.len().min(16) {
                        let level = if i == input { neutral(amplifier) } else { MUTE };
                        link.ask(node, SET_AMPLIFIER | OF_INPUT | (i as u32) << 8 | level);
                    }
                }
                at = (widget.inputs[input] - first) as usize;
            }
        }
        if outputs.is_empty() {
            return None;
        }
        let format = format(supported);
        for dac in dacs {
            link.ask(dac, SET_FORMAT | format.code);
            link.ask(dac, SET_STREAM | STREAM << 4);
        }
        Some(Self { outputs, format })
    }

    /// Turn on the outputs that are to be used now, and the others off. To be
    /// repeated when the codec reports that something was plugged or unplugged.
    pub fn route(&self, link: &mut impl Link) {
        let mut states = Vec::new();
        for o in &self.outputs {
            if o.detects && o.caps & NEEDS_TRIGGER != 0 {
                link.ask(o.pin, MEASURE_PIN);
                link.rest();
            }
            let plugged = o.detects && link.ask(o.pin, PIN_SENSE) >> 31 != 0;
            states.push((o.headphones, o.detects, plugged));
        }
        for (o, on) in self.outputs.iter().zip(choose(&states)) {
            const OUT: u32 = 0x40;
            const HEADPHONES: u32 = 0x80;
            let strong = if o.headphones && o.caps & CAN_DRIVE_HEADPHONES != 0 { HEADPHONES } else { 0 };
            link.ask(o.pin, SET_PIN | if on { OUT | strong } else { 0 });
            // Power for an amplifier outside of the codec
            if on && o.caps & HAS_EAPD != 0 {
                link.ask(o.pin, SET_EAPD | 2);
            }
        }
    }
}

/// Full power, and wait until it is there.
fn power_up(link: &mut impl Link, node: u32) {
    link.ask(node, SET_POWER);
    for _ in 0..50 {
        if link.ask(node, POWER) >> 4 & 15 == 0 {
            return;
        }
        link.rest();
    }
}
