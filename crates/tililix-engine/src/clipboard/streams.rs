//! The clipboard consumer of the parser's stream events.

use super::host::ClipboardHost;
use super::kitty5522::Kitty5522;
use super::osc1337::Osc1337;
use super::osc52::Osc52;
use super::policy::ClipboardPolicy;
use crate::parser::{Flow, StreamEvent, StreamKind};

/// What a clipboard machine may see and do: the live policy and the host.
pub struct ClipboardCx<'a> {
    /// The pane's live clipboard switches.
    pub policy: &'a ClipboardPolicy,
    /// Where effects, replies and reads go.
    pub host: &'a mut dyn ClipboardHost,
}

#[derive(Default)]
enum Machine {
    #[default]
    Idle,
    Osc52(Osc52),
    Osc1337(Osc1337),
    /// The OSC 5522 machine is open (its state lives in `ClipboardStreams::kitty`).
    Kitty,
}

/// Consumes `Begin`, `Data`, `End` and `Abort` for OSC 52, OSC 1337 and OSC 5522 strings.
///
/// Nothing is applied before `End`. `Flow::AbortStream` means the string is skipped: the parser
/// sends no `End` or `Abort` after it and the machine is idle again. An event of another kind
/// (`StreamKind::ApcKitty`) or with no open string is ignored.
#[derive(Default)]
pub struct ClipboardStreams {
    machine: Machine,
    kitty: Kitty5522,
}

impl ClipboardStreams {
    /// An idle consumer.
    pub fn new() -> ClipboardStreams {
        ClipboardStreams::default()
    }

    /// Handles one stream event; never returns `Flow::Stop`.
    pub fn event(&mut self, event: StreamEvent<'_>, cx: &mut ClipboardCx<'_>) -> Flow {
        match event {
            StreamEvent::Begin(kind) => {
                self.kitty.cancel();
                self.machine = match kind {
                    StreamKind::Osc52 => Machine::Osc52(Osc52::new()),
                    StreamKind::Osc1337 => Machine::Osc1337(Osc1337::new()),
                    StreamKind::Osc5522 => {
                        self.kitty.begin();
                        Machine::Kitty
                    }
                    StreamKind::ApcKitty => Machine::Idle,
                };
                Flow::Continue
            }
            StreamEvent::Data(bytes) => {
                let flow = match &mut self.machine {
                    Machine::Osc52(machine) => machine.data(bytes, cx.policy),
                    Machine::Osc1337(machine) => machine.data(bytes, cx.policy),
                    Machine::Kitty => self.kitty.data(bytes, cx.policy),
                    Machine::Idle => Flow::Continue,
                };
                if flow == Flow::AbortStream {
                    self.machine = Machine::Idle;
                    self.kitty.cancel();
                }
                flow
            }
            StreamEvent::End(terminator) => {
                match std::mem::take(&mut self.machine) {
                    Machine::Osc52(machine) => machine.end(terminator, cx),
                    Machine::Osc1337(machine) => machine.end(cx),
                    Machine::Kitty => self.kitty.end(terminator, cx),
                    Machine::Idle => {}
                }
                Flow::Continue
            }
            StreamEvent::Abort(_) => {
                self.machine = Machine::Idle;
                self.kitty.cancel();
                Flow::Continue
            }
        }
    }

    /// RIS: drops every machine and the open OSC 5522 transaction.
    pub fn reset(&mut self) {
        self.machine = Machine::Idle;
        self.kitty.reset();
    }

    /// An OSC 5522 write transaction is open.
    pub fn has_transaction(&self) -> bool {
        self.kitty.has_transaction()
    }

    /// Bytes the open OSC 5522 transaction holds, for memory tests and the harness.
    pub fn held_bytes(&self) -> usize {
        self.kitty.held_bytes()
    }
}
