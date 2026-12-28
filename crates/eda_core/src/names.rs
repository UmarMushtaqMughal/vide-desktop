//! What the usual port names mean.

/// How clearly a name says "clock". Lower is clearer.
pub fn clock_rank(name: &str) -> Option<u8> {
    match name.to_ascii_lowercase().as_str() {
        "clk" | "clock" => Some(0),
        "clk_i" | "i_clk" | "aclk" | "sys_clk" | "clk_in" => Some(1),
        name if name.contains("clk") || name.contains("clock") => {
            (!name.contains("en") && !name.contains("gate")).then_some(2)
        }
        _ => None,
    }
}

/// How clearly a name says "reset". Lower is clearer.
pub fn reset_rank(name: &str) -> Option<u8> {
    match name.to_ascii_lowercase().as_str() {
        "rst_n" | "rst" | "reset" | "reset_n" | "resetn" | "rstn" => Some(0),
        name => {
            // `awburst` and `first` have the letters but not the meaning.
            let name = name.replace("burst", "").replace("first", "");
            (name.contains("rst") || name.contains("reset")).then_some(1)
        }
    }
}

/// Whether a reset of this name is asserted when it is 0.
pub fn is_active_low(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    // `rst_in` ends with an n that says nothing about its polarity.
    let direction = ["_in", "_i"].iter().find_map(|suffix| name.strip_suffix(suffix));
    let core = direction.unwrap_or(&name);
    ["_n", "_ni", "_b", "_l", "rstn", "resetn"].iter().any(|suffix| core.ends_with(suffix))
        || ["nrst", "nreset", "n_rst", "n_reset"].iter().any(|prefix| core.starts_with(prefix))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clocks_and_resets_are_told_from_their_enables() {
        assert_eq!(clock_rank("clk"), Some(0));
        assert_eq!(clock_rank("CLK_I"), Some(1));
        assert_eq!(clock_rank("core_clk"), Some(2));
        assert_eq!(clock_rank("clk_en"), None);
        assert_eq!(clock_rank("data"), None);
        assert_eq!(reset_rank("arst_ni"), Some(1));
        for name in ["first", "awburst", "burst_len", "data"] {
            assert_eq!(reset_rank(name), None, "{name}");
        }
    }

    #[test]
    fn the_direction_is_not_the_polarity() {
        for name in ["rst_n", "rst_ni", "rst_n_i", "aresetn", "rstn_in", "nreset", "por_b"] {
            assert!(is_active_low(name), "{name}");
        }
        for name in ["rst", "rst_i", "rst_in", "reset", "reset_main"] {
            assert!(!is_active_low(name), "{name}");
        }
    }
}
