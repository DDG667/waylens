# WayLens

A native Rust + GTK4 / Libadwaita / `gtk4-layer-shell` + ONNX Runtime (`ort`) screen translator tailored for Wayland and **niri** (with full support for fractional scaling such as `1.6x`).

---

## Features

- **Region Capture (`waylens capture`)**: Freezes the screen in memory via `zwlr_screencopy_manager_v1`, runs local PP-OCRv4 (`ort` CPU by default, zero GPU VRAM contention; optional CUDA), merges horizontal lines and right-to-left vertical columns (manga/visual novels), and displays an interactive floating translation card.
- **Selection Translate (`waylens selection`)**: Reads Wayland primary selection or clipboard text directly via `wl-paste`.
- **Click-Through In-Place Overlay (`waylens overlay`)**: Renders background-sampled rounded patches directly over source text while restricting Wayland input events solely to the floating control pill (`cairo::Region` + `set_input_region`).
- **Live Watch (`waylens watch`)**: Persistently captures only the pinned region with reusable `wl_shm` buffers, detects changes with 2 KB `FrameFingerprint` luma sampling, debounces typewriter animations, deduplicates with Levenshtein similarity, and outputs to either a translucent bottom subtitle bar or an in-place overlay.
- **Hybrid VLM Set-of-Mark**: One-click multimodal VLM refinement (`OpenAI Compatible` endpoints, including Gemini/OpenAI/Qwen-VL/Ollama) with numbered Set-of-Mark bounding tags for accurate in-place overlay mapping.
- **Multi-Backend & Proxy**: Built-in free Google/Bing adapters, OpenAI-compatible LLM/VLM, DeepL/DeepLX, plus system env or custom HTTP/SOCKS5 proxy support.
- **Persistence & GUI**: SQLite translation cache & searchable history (`waylens history`), glossary profile manager (`waylens glossary`), Libadwaita Preferences (`waylens settings`) with `config.toml` hot-reload, and `StatusNotifierItem` system tray.

## Wayland & niri Architecture Highlights

- **Fractional Scaling (`1.6x`)**: Reads logical geometry & scale via `niri msg -j outputs` (with `wl_output` / `xdg_output` fallback), crops OCR inputs at full physical resolution, and maps boxes back to Cairo logical coordinates.
- **Zero Self-Capture Loops**: Uses `layer-rule` namespace `^waylens-(overlay|subtitle|watch-frame)$` with `block-out-from "screen-capture"` in niri so screen captures and live watch never see WayLens overlays.

## Prerequisites (Arch Linux)

```bash
sudo pacman -S gtk4 libadwaita gtk4-layer-shell wl-clipboard
```

## Build & Install

```bash
# Release build (native layer-shell enabled by default)
cargo build --release --locked

# Or build and install as an Arch package
cd packaging && makepkg -si
```

## Quick Start

```bash
# 1. Download PP-OCRv4 ONNX models (supports --mirror https://hf-mirror.com)
waylens models download

# 2. Start daemon (or enable systemd user service)
waylens daemon &
# systemctl --user enable --now waylens.service

# 3. Print recommended ~/.config/niri/config.kdl bindings & layer rules
waylens niri-config
```

Interactive CLI commands (`capture`, `selection`, `overlay`, `watch`, `settings`, `history`, `glossary`) will also auto-start `waylens daemon` on demand if it is not already running.

## CLI Commands

| Command | Description |
| :--- | :--- |
| `waylens daemon` | Run background daemon (pre-warms OCR, tray, IPC, config watcher) |
| `waylens capture` | Freeze screen, select region, OCR & show translation card |
| `waylens selection` | Translate current Wayland primary selection or clipboard |
| `waylens overlay` | Select region for click-through in-place translated patches |
| `waylens watch` | Pin a region for live change-triggered translation |
| `waylens watch-pause` / `watch-stop` | Control active watch session |
| `waylens settings` / `history` / `glossary` | Open Libadwaita Preferences, History, or Glossary |
| `waylens models download` / `status` | Manage local PP-OCRv4 ONNX models |
| `waylens translate <TEXT>` | Direct CLI translation |
| `waylens ocr-test <IMAGE>` | Benchmark local PP-OCR recognition on an image |

## Configuration

Settings live at `~/.config/waylens/config.toml` (auto-created on first run, synced with the GUI Preferences window, and hot-reloaded on external edits). SQLite cache/history/glossary and ONNX models are stored under `~/.local/share/waylens/`.

## License

[MIT](LICENSE)
