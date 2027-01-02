//! Linux with NVIDIA's own driver: videos are decoded by the processor.
//!
//! GStreamer, which plays videos for the web engine, prefers the decoders of the graphics card
//! (its "nvcodec" plugin). With them YouTube's videos stayed black at 0:00 on a PC like that
//! (WebKitGTK 2.52.6, X11, driver 595); without them they played. The engine has no setting for it.

/// GStreamer reads here which of its parts to prefer. The engine's processes inherit it.
const RANKS: &str = "GST_PLUGIN_FEATURE_RANK";

/// Call it before anything else runs: it changes the environment. Who has set [`RANKS`], even to
/// nothing, has chosen for themselves: `GST_PLUGIN_FEATURE_RANK= litewolf` uses the card.
pub fn choose_decoders() {
    // (only NVIDIA's own driver has this file)
    if let Some(ranks) = ranks(std::path::Path::new("/proc/driver/nvidia/version").exists(), std::env::var_os(RANKS).is_some()) {
        std::env::set_var(RANKS, ranks);
    }
}

/// What to set. None: leave it as it is.
fn ranks(nvidia: bool, chosen: bool) -> Option<String> {
    if !nvidia || chosen {
        return None;
    }
    let mut all = Vec::new();
    for codec in ["h264", "h265", "vp8", "vp9", "av1"] {
        all.push(format!("nv{codec}dec:NONE"));
        // (a second card's have names of their own, and would be next in line)
        all.extend((1..4).map(|card| format!("nv{codec}device{card}dec:NONE")));
    }
    all.extend(["h264", "h265"].map(|codec| format!("vulkan{codec}dec:NONE")));
    Some(all.join(","))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_nvidias_decoders_are_left_out_and_only_if_nobody_chose() {
        let set = ranks(true, false).unwrap();
        let parts: Vec<&str> = set.split(',').collect();
        for there in ["nvh264dec:NONE", "nvvp9dec:NONE", "nvav1dec:NONE", "nvh264device1dec:NONE", "vulkanh264dec:NONE"] {
            assert!(parts.contains(&there), "{there}");
        }
        assert!(parts.iter().all(|p| p.starts_with("nv") || p.starts_with("vulkan")), "{set}");
        assert_eq!(ranks(true, true), None);
        assert_eq!(ranks(false, false), None);
    }
}
