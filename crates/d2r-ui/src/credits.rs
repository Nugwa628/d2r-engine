//! Options window credits. The character selection credits roll uses the installed game data instead.

/// Viewer build and adjacent files. The connected client does not populate these flags.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Build {
    /// The viewer links the NVIDIA NGX loader for DLSS Neural Rendering or Super Resolution.
    pub ngx: bool,
    /// ffmpeg.exe is beside the viewer executable.
    pub ffmpeg: bool,
    /// phonon.dll is beside the viewer executable, regardless of playback state.
    pub steam: bool,
}

/// Whether phonon.dll (Steam Audio) lies next to the running exe (the package's bin\phonon.dll).
pub fn phonon_beside_exe() -> bool {
    std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(|d| d.join("phonon.dll").is_file()))
        .unwrap_or(false)
}

/// Steam Audio attribution and component notices for the viewer.
pub const STEAM_AUDIO: [&str; 2] = [
    "- Steam Audio 4.8.1 - Copyright 2017-2023 Valve Corporation - Apache License 2.0",
    "Positioned sound (HRTF on headphones, panning on speakers). Contains Intel IPP, FFTS, PFFFT, MySOFA, Intel Embree, AMD RadeonRays, AMD TrueAudio Next, CIPIC HRTF Database and Google Spherical Harmonics Library under their own licences: THIRD_PARTY\\steam-audio. Not affiliated with or endorsed by Valve.",
];

/// Whether ffmpeg.exe lies next to the running exe (the package's bin\ffmpeg.exe).
pub fn ffmpeg_beside_exe() -> bool {
    std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(|d| d.join("ffmpeg.exe").is_file()))
        .unwrap_or(false)
}

/// Viewer recording instructions when there is no adjacent ffmpeg.exe.
pub const FFMPEG_ABSENT: &str =
    "ffmpeg is not included; recording (key K) uses an ffmpeg.exe found on this PC.";

/// One section: a title and its paragraphs (a paragraph starting with "- " is a list item).
#[derive(Clone, Debug, PartialEq)]
pub struct Section {
    pub title: &'static str,
    pub body: Vec<String>,
}

const TOOLTIP_CREDIT: &str = "Item tooltip formatting and color references: D2ItemToolkit by Resurrected Trader (MIT). https://github.com/ResurrectedTrader/D2ItemToolkit";
const TRADEMARK: &str = "Diablo II: Resurrected is a trademark of Blizzard Entertainment, Inc.";
const DXC: &str =
    "- dxcompiler.dll is the Microsoft DirectX Shader Compiler. See licenses\\DXC\\ for notices.";

/// The default viewer build and the connected client can have identical feature flags.
/// Only the client uses the playtest package's notice layout.
pub(crate) fn sections_for_host(build: Build, client_hosted: bool) -> Vec<Section> {
    if !client_hosted {
        return sections(build);
    }

    vec![
        Section {
            title: "D2R Client",
            body: paragraphs(&[
                "This independent client reads game data from your Diablo II: Resurrected (PC) installation. The package includes no Blizzard game files.",
                "This project is not affiliated with or endorsed by Blizzard Entertainment.",
                TRADEMARK,
            ]),
        },
        Section {
            title: "Credits",
            body: paragraphs(&[
                TOOLTIP_CREDIT,
                "Thanks to The Phrozen Keep community for D2MOO and to the Redivivus contributors for their work on classic game mechanics.",
            ]),
        },
        Section {
            title: "Parts and Licences",
            body: paragraphs(&[
                "See licenses\\README.txt for the package's licences and notices.",
                "- d2r-client.exe, d2r-realm.exe and the shared engine use AGPL-3.0-or-later. See licenses\\LICENSE.txt.",
                "- The client uses casc-reader (MIT) to read installed game archives. https://github.com/5andr0/casc-reader-rs",
                "- See licenses\\crate-licences.txt for Rust dependency licences and licenses\\notices\\THIRD-PARTY-SOURCES.txt for adapted source credits.",
                "- dxbc-shader-translator.exe is a separate program under AGPL-3.0-or-later combined with third-party GPL-3.0-or-later crates. See licenses\\dxbc-shader-translator\\GPL-SOURCE.txt and https://github.com/5andr0/dxbc-shader-translator",
                DXC,
                "- d2-server.exe hosts local TCP/IP games. See licenses\\d2-server\\README.txt.",
                "- Recording uses FFmpeg, a separate program you install yourself. The package does not include ffmpeg.exe.",
            ]),
        },
    ]
}

fn paragraphs(lines: &[&str]) -> Vec<String> {
    lines.iter().map(|line| line.to_string()).collect()
}

/// About text for the legacy viewer and its preview.
pub fn sections(b: Build) -> Vec<Section> {
    let ffmpeg = if b.ffmpeg {
        "- ffmpeg.exe: FFmpeg, a separate program under the GNU GPL version 2 or later, started by the recorder (THIRD_PARTY\\ffmpeg\\; its source archives are named in THIRD_PARTY\\ffmpeg\\SOURCE.txt).".to_string()
    } else {
        format!("- {FFMPEG_ABSENT}")
    };
    let nvidia = if b.ngx {
        paragraphs(&[
            "This application uses NVIDIA DLSS through NVIDIA NGX. The NVIDIA DLSS Neural Rendering runtime (nvngx_dlssnr.dll) is not included. On NVIDIA RTX cards the viewer loads your own NVIDIA-signed copy from a game you have installed, or a copy you put into the bin folder; without one it runs without it.",
            "The viewer statically links NVIDIA's NGX loader of the NVIDIA DLSS SDK (THIRD_PARTY\\NVIDIA-DLSS-SDK-LICENSE.txt, THIRD_PARTY\\NVIDIA-RTX-SDK-LICENSE.txt).",
            "NVIDIA, DLSS and RTX are trademarks of NVIDIA Corporation.",
        ])
    } else {
        paragraphs(&[
            "This viewer is built without the NVIDIA NGX loader: it contains no NVIDIA code and does not use DLSS.",
        ])
    };
    let mut parts = paragraphs(&[
        "See LICENSE, NOTICE.md and THIRD_PARTY.md for every part of d2r-engine and its licence:",
        "- d2r-engine and this viewer: AGPL-3.0-or-later (LICENSE, NOTICE.md), with third-party Rust crates and adapted source notices under their own licences (THIRD_PARTY.md).",
        "- dxbc-shader-translator.exe: a separate program under AGPL-3.0-or-later combined with third-party GPL-3.0-or-later crates. Source: https://github.com/5andr0/dxbc-shader-translator",
        &ffmpeg,
        DXC,
        "- casc-reader (MIT) reads your installed game archives. Source: https://github.com/5andr0/casc-reader-rs",
    ]);
    if b.steam {
        parts.extend(STEAM_AUDIO.iter().map(|x| x.to_string()));
    }
    vec![
        Section {
            title: "D2RVS",
            body: paragraphs(&[
                "D2RVS draws Diablo II: Resurrected's Act I outdoors from the files of your own installation in a renderer of its own. It is an independent project: not the game, not a mod of it, not affiliated with or endorsed by Blizzard Entertainment.",
                TOOLTIP_CREDIT,
            ]),
        },
        Section {
            title: "NVIDIA DLSS",
            body: nvidia,
        },
        Section {
            title: "Parts and Licences",
            body: parts,
        },
        Section {
            title: "Game Data",
            body: paragraphs(&[
                "No game file is included, and no file converted from one. Diablo II: Resurrected (PC) is needed: everything the viewer shows is read from your own installation.",
                TRADEMARK,
            ]),
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    const BARE: Build = Build {
        ngx: false,
        ffmpeg: false,
        steam: false,
    };
    const FULL: Build = Build {
        ngx: true,
        ffmpeg: true,
        steam: true,
    };

    fn text(build: Build, client_hosted: bool) -> String {
        sections_for_host(build, client_hosted)
            .into_iter()
            .flat_map(|section| std::iter::once(section.title.to_owned()).chain(section.body))
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn client_credits_identify_each_program_and_its_notices() {
        let client = text(BARE, true);
        let check = |part: &str, details: &[&str]| {
            let line = client.lines().find(|line| line.contains(part)).expect(part);
            for &detail in details {
                assert!(line.contains(detail), "{part} missing {detail}");
            }
        };
        check(
            "d2r-client.exe",
            &[
                "d2r-realm.exe",
                "AGPL-3.0-or-later",
                r"licenses\LICENSE.txt",
            ],
        );
        check(
            "casc-reader",
            &["MIT", "https://github.com/5andr0/casc-reader-rs"],
        );
        check(
            "dxbc-shader-translator.exe",
            &[
                "separate program under AGPL-3.0-or-later",
                r"licenses\dxbc-shader-translator\GPL-SOURCE.txt",
                "https://github.com/5andr0/dxbc-shader-translator",
            ],
        );
        check(
            "dxcompiler.dll",
            &["Microsoft DirectX Shader Compiler", r"licenses\DXC\"],
        );
        check("d2-server.exe", &[r"licenses\d2-server\README.txt"]);
        check(
            "FFmpeg",
            &["install yourself", "does not include ffmpeg.exe"],
        );
        for notice in [
            r"licenses\README.txt",
            r"licenses\crate-licences.txt",
            r"licenses\notices\THIRD-PARTY-SOURCES.txt",
            "The Phrozen Keep community",
            "D2MOO",
            "Redivivus contributors",
            "includes no Blizzard game files",
        ] {
            assert!(client.contains(notice), "{notice}");
        }
    }

    #[test]
    fn host_selects_the_page_independently_of_viewer_features() {
        let client = text(BARE, true);
        assert_eq!(client, text(FULL, true));
        for legacy in [
            "viewer",
            "D2RVS",
            "Cascette",
            "THIRD_PARTY",
            "dxil.dll",
            "NVIDIA",
            "Steam Audio",
            "key K",
        ] {
            assert!(!client.contains(legacy), "{legacy}");
        }
        for build in [BARE, FULL] {
            assert_eq!(sections_for_host(build, false), sections(build));
            assert!(text(build, false).contains("D2RVS"));
        }
    }

    #[test]
    fn both_hosts_credit_the_tooltip_author_and_game_owner() {
        for client_hosted in [false, true] {
            let t = text(BARE, client_hosted);
            assert!(t.contains("D2ItemToolkit by Resurrected Trader (MIT)"));
            assert!(t.contains("https://github.com/ResurrectedTrader/D2ItemToolkit"));
            assert!(
                t.contains("Diablo II: Resurrected is a trademark of Blizzard Entertainment, Inc.")
            );
            assert!(t.contains("not affiliated with or endorsed by Blizzard Entertainment"));
        }
    }

    #[test]
    fn viewer_credits_follow_each_optional_component() {
        for ngx in [false, true] {
            for ffmpeg in [false, true] {
                for steam in [false, true] {
                    let t = text(Build { ngx, ffmpeg, steam }, false);
                    for credit in [
                        "uses NVIDIA DLSS through NVIDIA NGX",
                        "NVIDIA, DLSS and RTX are trademarks of NVIDIA Corporation.",
                        "nvngx_dlssnr.dll) is not included",
                        "NVIDIA-DLSS-SDK-LICENSE.txt",
                        "NVIDIA-RTX-SDK-LICENSE.txt",
                    ] {
                        assert_eq!(t.contains(credit), ngx, "{credit}");
                    }
                    assert_eq!(t.contains("contains no NVIDIA code"), !ngx);
                    assert_eq!(t.contains(FFMPEG_ABSENT), !ffmpeg);
                    assert_eq!(t.contains("ffmpeg.exe: FFmpeg, a separate program under the GNU GPL version 2 or later"), ffmpeg);
                    assert_eq!(t.contains("Steam Audio 4.8.1 - Copyright 2017-2023 Valve Corporation - Apache License 2.0"), steam);
                    assert_eq!(
                        t.contains("Not affiliated with or endorsed by Valve."),
                        steam
                    );
                }
            }
        }
    }

    #[test]
    fn viewer_credits_identify_engine_and_casc_reader() {
        let viewer = text(BARE, false);
        assert!(viewer.contains("d2r-engine and this viewer: AGPL-3.0-or-later"));
        assert!(viewer.contains("casc-reader (MIT)"));
        assert!(viewer.contains("https://github.com/5andr0/casc-reader-rs"));
        assert!(viewer.contains("dxbc-shader-translator.exe: a separate program under AGPL-3.0-or-later"));
        for stale in [
            "map-viewer.exe",
            "MIT licence",
            "THIRD_PARTY\\PROVENANCE.txt",
            "Cascette",
            "cascette-rs",
        ] {
            assert!(!viewer.contains(stale), "{stale}");
        }
    }
}
