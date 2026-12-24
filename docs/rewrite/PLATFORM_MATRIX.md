# Target platform matrix

| Target | v4.1.7 published package | v5 Core | v5 Computer Use |
|---|---|---|---|
| Windows x64 | Desktop and CLI | NOT_RUN | NOT_RUN; first exact-window lane |
| Windows ARM64 | No v4.1.7 asset | NOT_RUN | NOT_RUN |
| Ubuntu 24.04 x64 | Linux x64 Desktop and CLI | NOT_RUN on Ubuntu | NOT_RUN; GNOME Wayland and X11 separately |
| Linux ARM64 | Desktop and CLI | NOT_RUN | NOT_RUN |
| macOS Apple Silicon | Desktop package; native GUI scope not advertised | NOT_RUN | NOT_RUN; signed host/TCC evidence required |
| macOS Intel | No v4.1.7 asset | NOT_RUN | NOT_RUN |

Debian 13 x64 development ran the pure Rust tests only. GNOME/Wayland, XWayland,
KDE, XFCE, AT-SPI and display/input grants are separate capability rows, not
inferred from a package compiling. Do not switch a user's display server or
change permissions to make a test pass.
