use wellen::{BitVecRef, SignalValueRef, States};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Radix {
    #[default]
    Hex,
    Binary,
    Unsigned,
    Signed,
    Ascii,
}

impl Radix {
    pub const ALL: [Self; 5] = [Self::Hex, Self::Binary, Self::Unsigned, Self::Signed, Self::Ascii];

    pub fn name(self) -> &'static str {
        match self {
            Self::Hex => "hex",
            Self::Binary => "bin",
            Self::Unsigned => "dec",
            Self::Signed => "signed",
            Self::Ascii => "ascii",
        }
    }

    pub fn next(self) -> Self {
        let at = Self::ALL.iter().position(|radix| *radix == self).unwrap_or(0);
        Self::ALL[(at + 1) % Self::ALL.len()]
    }
}

pub fn format_value(value: SignalValueRef<'_>, radix: Radix) -> String {
    match value {
        SignalValueRef::Event => "event".into(),
        SignalValueRef::String(text) => text.into(),
        SignalValueRef::Real(value) => format!("{value}"),
        SignalValueRef::BitVec(bits) => format_bits(&bits, radix),
    }
}

fn format_bits(bits: &BitVecRef<'_>, radix: Radix) -> String {
    if bits.width() == 1 {
        return bits.get_bit(0).as_ascii().to_string();
    }
    let known = bits.find_min_states() == States::Two;
    let msb_first = || bits.iter_msb_to_lsb().map(u8::from);
    match radix {
        Radix::Binary => format!("0b{}", bits.bit_string()),
        // A number with an unknown digit has no decimal form, and decimal digits past 128 bits
        // tell nobody anything.
        Radix::Unsigned | Radix::Signed if known && bits.width() <= 128 => {
            let magnitude = msb_first().fold(0u128, |sum, bit| sum << 1 | u128::from(bit));
            let negative = radix == Radix::Signed && msb_first().next() == Some(1);
            if negative {
                let modulus = 1u128.checked_shl(bits.width()).unwrap_or(0);
                format!("-{}", modulus.wrapping_sub(magnitude))
            } else {
                magnitude.to_string()
            }
        }
        Radix::Ascii if known && bits.width() % 8 == 0 => {
            let digits: Vec<u8> = msb_first().collect();
            digits
                .chunks(8)
                .map(|byte| byte.iter().fold(0u8, |sum, bit| sum << 1 | bit))
                .skip_while(|&byte| byte == 0)
                .map(|byte| if (b' '..=b'~').contains(&byte) { byte as char } else { '.' })
                .collect()
        }
        _ => format!("0x{}", hex_digits(bits)),
    }
}

/// One digit per four bits. `x` and `z` mean all four are, capitals that only some are.
fn hex_digits(bits: &BitVecRef<'_>) -> String {
    let characters: Vec<char> = bits.bit_string().chars().collect();
    let (partial, full) = characters.split_at(characters.len() % 4);
    let groups = (!partial.is_empty()).then_some(partial).into_iter().chain(full.chunks(4));
    groups
        .map(|group| {
            if group.iter().all(|c| matches!(c, '0' | '1')) {
                let value = group.iter().fold(0, |sum, c| sum << 1 | u32::from(*c == '1'));
                return char::from_digit(value, 16).unwrap_or('?').to_ascii_uppercase();
            }
            let all = |wanted: char| group.iter().all(|c| *c == wanted);
            match () {
                () if all('x') => 'x',
                () if all('z') => 'z',
                () if group.contains(&'x') => 'X',
                () if group.contains(&'z') => 'Z',
                () => '?',
            }
        })
        .collect()
}
