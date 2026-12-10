//! The stack frames of the host module's functions, read from its
//! disassembly (objdump or llvm-objdump, `-d --no-show-raw-insn`). The
//! module's build reads them from every module it makes and fails on a frame
//! larger than the kernels' own mark, and on a function whose frame cannot be
//! read: a fault may run the module deep in a system call's own stack, and
//! its Zig part is compiled where no `-Wframe-larger-than` reaches.

/// The largest frame a function of the module may have, in bytes: the
/// kernels' own CONFIG_FRAME_WARN. A frame of exactly this size passes.
pub const MOST_FRAME: u64 = 1024;

/// What the frames of one module come to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frames {
    /// How many functions were read.
    pub functions: usize,
    /// Each function that takes stack of its own, with how much: the most
    /// the stack pointer is moved down anywhere in its body, by `sub`, a
    /// negative `add`, `lea -N(%rsp)` or an alignment, plus 8 bytes for each
    /// push in its body.
    pub taken: Vec<(String, u64)>,
    /// How many of those move the stack pointer down themselves (`sub`, a
    /// negative `add`, `lea`, an alignment), not only push.
    pub moving: usize,
}

impl Frames {
    /// The functions whose frame is larger than [`MOST_FRAME`], largest first.
    pub fn larger(&self) -> Vec<(String, u64)> {
        let mut larger: Vec<(String, u64)> = self
            .taken
            .iter()
            .filter(|(_, bytes)| *bytes > MOST_FRAME)
            .cloned()
            .collect();
        larger.sort_by_key(|(_, bytes)| std::cmp::Reverse(*bytes));
        larger
    }

    /// The largest frame read, if any function takes stack.
    pub fn largest(&self) -> Option<&(String, u64)> {
        self.taken.iter().max_by_key(|(_, bytes)| *bytes)
    }
}

/// A function whose frame cannot be read: it moves the stack pointer by an
/// amount the disassembly does not say (a register, `enter`, a stack probe),
/// or no function was found at all.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unreadable(pub String);

impl std::fmt::Display for Unreadable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// Calls that move the stack by an amount only known when they run.
const PROBES: [&str; 4] = [
    "__chkstk",
    "___chkstk_ms",
    "__probestack",
    "__rust_probestack",
];

/// One function as it is read: its name, the most its stack pointer moved
/// down at once, its pushes, and a push not yet known to be undone by the
/// very next instruction (`push $imm; pop %reg` loads a constant and leaves
/// the stack where it was).
struct Reading {
    name: String,
    moved: u64,
    pushes: u64,
    pending: bool,
}

impl Reading {
    fn bytes(&self) -> u64 {
        self.moved + 8 * (self.pushes + u64::from(self.pending))
    }
}

/// Reads every function of a disassembly.
pub fn read(disassembly: &str) -> Result<Frames, Unreadable> {
    let mut functions = 0;
    let mut moving = 0;
    let mut taken = Vec::new();
    let mut current: Option<Reading> = None;
    for line in disassembly.lines() {
        if let Some(name) = line
            .strip_suffix(">:")
            .and_then(|head| head.split_once(" <"))
            .map(|(_, name)| name)
        {
            if let Some(done) = current.take() {
                moving += usize::from(done.moved > 0);
                if done.bytes() > 0 {
                    taken.push((done.name.clone(), done.bytes()));
                }
            }
            functions += 1;
            current = Some(Reading {
                name: name.to_owned(),
                moved: 0,
                pushes: 0,
                pending: false,
            });
            continue;
        }
        let Some(reading) = current.as_mut() else {
            continue;
        };
        // An instruction line is `  1d:\tsub    $0x20,%rsp` (objdump) or
        // `  1d:  \tsubq\t$0x20, %rsp  # imm = 0x20` (llvm-objdump): the text
        // after the address, comments dropped, spaces dropped.
        let Some((address, rest)) = line.split_once(':') else {
            continue;
        };
        let address = address.trim();
        if address.is_empty() || !address.chars().all(|c| c.is_ascii_hexdigit()) {
            continue;
        }
        let instruction: String = rest
            .split('#')
            .next()
            .unwrap_or("")
            .split_whitespace()
            .collect();
        if reading.pending {
            reading.pending = false;
            if instruction.starts_with("pop") {
                continue;
            }
            reading.pushes += 1;
        }
        match stack_move(&instruction) {
            Move::Down(bytes) => reading.moved = reading.moved.max(bytes),
            Move::Push => reading.pending = true,
            Move::None => {}
            Move::Unknown => {
                return Err(Unreadable(format!(
                    "{} moves the stack pointer by an amount that cannot be read: {}",
                    reading.name,
                    rest.trim()
                )));
            }
        }
    }
    if let Some(done) = current.take() {
        moving += usize::from(done.moved > 0);
        if done.bytes() > 0 {
            taken.push((done.name.clone(), done.bytes()));
        }
    }
    if functions == 0 {
        return Err(Unreadable(
            "no function was read: the disassembly is not in a form this build knows".into(),
        ));
    }
    Ok(Frames {
        functions,
        taken,
        moving,
    })
}

enum Move {
    Down(u64),
    Push,
    None,
    Unknown,
}

/// How one instruction, its spaces dropped, moves the stack pointer.
fn stack_move(instruction: &str) -> Move {
    let mnemonic: String = instruction
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric())
        .collect();
    let operands = &instruction[mnemonic.len()..];
    if mnemonic == "enter" || mnemonic == "enterq" {
        return Move::Unknown;
    }
    if mnemonic.starts_with("push") {
        return Move::Push;
    }
    if mnemonic.starts_with("call")
        && PROBES
            .iter()
            .any(|probe| operands.contains(&format!("<{probe}")))
    {
        return Move::Unknown;
    }
    let Some(source) = operands.strip_suffix(",%rsp") else {
        return Move::None;
    };
    // A compare or a test reads the stack pointer and leaves it.
    if ["cmp", "test"]
        .iter()
        .any(|reads| mnemonic.starts_with(reads))
    {
        return Move::None;
    }
    match mnemonic.trim_end_matches('q') {
        "sub" => match immediate(source) {
            Some(value) if value >= 0 => Move::Down(value.unsigned_abs()),
            Some(_) => Move::None,
            None => Move::Unknown,
        },
        "add" => match immediate(source) {
            Some(value) if value < 0 => Move::Down(value.unsigned_abs()),
            Some(_) => Move::None,
            None => Move::Unknown,
        },
        "and" => match immediate(source) {
            // Aligning the stack down moves it by less than the alignment.
            Some(value) if value < 0 => Move::Down(value.unsigned_abs()),
            _ => Move::Unknown,
        },
        "lea" => match source.strip_suffix("(%rsp)").map(displacement) {
            Some(Some(value)) if value < 0 => Move::Down(value.unsigned_abs()),
            Some(Some(_)) => Move::None,
            Some(None) => Move::Unknown,
            // Back to where the frame pointer says: the epilogue.
            None if source.ends_with("(%rbp)") => Move::None,
            None => Move::Unknown,
        },
        "mov" if source == "%rbp" => Move::None,
        _ => Move::Unknown,
    }
}

/// `$0x20`, `$-0x10` or a 64-bit two's complement such as `$0xfffffffffffffff0`.
fn immediate(source: &str) -> Option<i64> {
    displacement(source.strip_prefix('$')?)
}

fn displacement(text: &str) -> Option<i64> {
    let (negative, hex) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text),
    };
    let value = u64::from_str_radix(hex.strip_prefix("0x")?, 16).ok()?;
    let signed = value.cast_signed();
    Some(if negative { -signed } else { signed })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frames_of(text: &str) -> Result<Frames, Unreadable> {
        read(text)
    }

    #[test]
    fn a_frame_taken_after_an_early_branch_is_read() {
        let text = "\
0000000000000010 <late>:
  10:\tcall   15 <late+0x5>
  15:\ttest   %rdi,%rdi
  18:\tje     40 <late+0x30>
  1a:\tpush   %rbp
  1b:\tsub    $0x1008,%rsp
  22:\tadd    $0x1008,%rsp
  29:\tpop    %rbp
  2a:\tret
";
        let frames = frames_of(text).unwrap();
        assert_eq!(frames.taken, vec![("late".to_owned(), 0x1008 + 8)]);
        assert_eq!(frames.larger(), vec![("late".to_owned(), 4112)]);
    }

    #[test]
    fn llvm_objdump_forms_negative_adds_and_lea_are_read() {
        let text = "\
0000000000000010 <a>:
      10:      \tpushq\t%rbp
      11:      \tsubq\t$0x20, %rsp           # imm = 0x20
0000000000000040 <b>:
      40:      \taddq\t$-0x500, %rsp
0000000000000060 <c>:
      60:      \tleaq\t-0x600(%rsp), %rsp
      68:      \tleaq\t-0x10(%rbp), %rsp
0000000000000080 <d>:
      80:      \tadd    $0xfffffffffffffb00,%rsp
";
        let frames = frames_of(text).unwrap();
        assert_eq!(frames.functions, 4);
        assert_eq!(
            frames.taken,
            vec![
                ("a".to_owned(), 0x28),
                ("b".to_owned(), 0x500),
                ("c".to_owned(), 0x600),
                ("d".to_owned(), 0x500)
            ]
        );
        assert_eq!(
            frames.larger(),
            vec![
                ("c".to_owned(), 0x600),
                ("b".to_owned(), 0x500),
                ("d".to_owned(), 0x500)
            ]
        );
    }

    #[test]
    fn exactly_the_mark_passes_and_one_byte_more_does_not() {
        let at = "0000000000000010 <at>:\n  10:\tsub    $0x400,%rsp\n";
        assert!(frames_of(at).unwrap().larger().is_empty());
        let over = "0000000000000010 <over>:\n  10:\tpush   %rbx\n  11:\tsub    $0x3f9,%rsp\n";
        assert_eq!(
            frames_of(over).unwrap().larger(),
            vec![("over".to_owned(), 1025)]
        );
    }

    #[test]
    fn a_move_by_a_register_enter_or_a_stack_probe_is_refused() {
        for body in [
            "  10:\tsub    %rax,%rsp\n",
            "  10:\tenter  $0x10,$0x0\n",
            "  10:\tcall   20 <__chkstk>\n",
            "  10:\tmov    %rax,%rsp\n",
        ] {
            let text = format!("0000000000000010 <f>:\n{body}");
            assert!(frames_of(&text).is_err(), "{body}");
        }
    }

    #[test]
    fn a_push_the_next_instruction_pops_moves_nothing() {
        let text = "\
0000000000000010 <f>:
  10:\tpush   %rbx
  11:\tsub    $0x10,%rsp
  15:\tpush   $0x40
  17:\tpop    %rax
  18:\tpush   $0x2
  1a:\tpop    %rcx
  1b:\tpush   %r12
  1d:\tcall   30 <g>
";
        assert_eq!(
            frames_of(text).unwrap().taken,
            vec![("f".to_owned(), 0x10 + 16)]
        );
    }

    #[test]
    fn a_compare_with_the_stack_pointer_moves_nothing() {
        let text = "0000000000000010 <f>:\n  10:\tcmp    %rcx,%rsp\n  13:\ttest   %rax,%rsp\n      16:      \tcmpq\t%rcx, %rsp\n";
        assert_eq!(frames_of(text).unwrap().taken, vec![]);
    }

    #[test]
    fn a_text_with_no_function_is_refused() {
        assert!(frames_of("not a disassembly\n").is_err());
    }
}
