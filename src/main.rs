mod map;
mod physics;
mod search;
mod viewer;

use std::{env, path::PathBuf};

use anyhow::{Context, Result, bail};
use bevy::app::AppExit;

const DEFAULT_GAME_DIR: &str =
    r"C:\Program Files (x86)\Steam\steamapps\common\Counter-Strike Global Offensive";

fn main() -> Result<AppExit> {
    let mut arguments = env::args_os().skip(1);
    let mut game_dir = PathBuf::from(DEFAULT_GAME_DIR);
    let mut inspect = false;

    while let Some(argument) = arguments.next() {
        match argument.to_str() {
            Some("--game-dir") => {
                game_dir = arguments.next().context("--game-dir needs a path")?.into();
            }
            Some("--inspect") => inspect = true,
            Some("-h" | "--help") => {
                println!(
                    "Mirage Lineup Finder\n\nUsage: cs2-lineup-finder [--game-dir PATH] [--inspect]\n\n  --game-dir PATH  Counter-Strike 2 installation directory\n  --inspect        Print details about imported Mirage geometry"
                );
                return Ok(AppExit::Success);
            }
            _ => bail!(
                "Unknown argument {}. See --help.",
                argument.to_string_lossy()
            ),
        }
    }

    if inspect {
        let geometry = map::load_map(&game_dir, map::MIRAGE_ID)?;
        let display = map::load_render_map(&game_dir, map::MIRAGE_ID)?;
        let display_triangles: usize = display.iter().map(|batch| batch.indices.len() / 3).sum();
        println!(
            "{}: {} display triangles, {} projectile triangles, {} player-only clip triangles, {} navigation triangles",
            geometry.name,
            display_triangles,
            geometry.triangles.len(),
            geometry.player_clip.len(),
            geometry.navigation.len()
        );
        return Ok(AppExit::Success);
    }

    Ok(viewer::run(game_dir))
}
