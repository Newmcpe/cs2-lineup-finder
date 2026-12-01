# Mirage Lineup Finder

An offline Counter-Strike 2 utility for finding practice lineups on Mirage. It reads the installed map's display meshes, collision, and navigation data. The Windows build uses Rust edition 2024 and Bevy 0.19.

## Screenshots

The viewer is shown with a mock smoke lineup from Tetris to A site.

![Mirage overview showing the launch zone, trajectory, and lineup sidebar](docs/screenshots/lineup-overview.png)

![Closer view of the smoke landing marker and selected lineup](docs/screenshots/lineup-detail.png)

## Run from source

From this directory, use Rust 1.95 or later and the Windows MSVC build tools:

```powershell
cargo run --release --locked
```

The app defaults to the Steam installation under `C:\Program Files (x86)\Steam\steamapps\common\Counter-Strike Global Offensive`. To use a different installation, pass `--game-dir "D:\path\to\Counter-Strike Global Offensive"` after `cargo run --release --locked --`.

The Windows viewer uses DirectX 12 by default. The Bevy `WGPU_BACKEND` environment variable can override it.

## Find a lineup

Mirage opens at Bombsite A in a fly camera. Hold the right mouse button and drag to look around. Use **WASD** to move, **Q/E** to change height, and **Shift** to fly faster. Use the presets to jump to Mid or Bombsite B, or switch to **Overview** to inspect a full trajectory.

1. Click a landing point. For a flashbang or HE airburst, use the target height control to lift the target off the surface.
2. Choose a **Launch zone**. The map outlines the selected callout's search volume in cyan. Selecting a zone frames it in the fly camera. **View zone** jumps to it from either view. The 25 callouts include T Spawn, Pit, Tetris, A Ramp, Mid Window, and B Apartments.
3. For a fixed player start, select **Exact start** and click walkable ground inside that zone. Clearing the point searches the whole selected zone.
4. Choose a grenade and optionally filter throw style and strength. **W + jump** starts from rest and presses forward and jump together. **Right click** searches Mouse2 throws, and **Left + right click** searches throws made with both buttons. Click **Find lineups** or press **Enter**. The sidebar ranks up to five distinct simulated throws by miss distance. Select a result to see its instructions and copy the practice command.
5. In a local Mirage practice session, enable `sv_cheats 1`, paste the command, and follow the result's throw instructions. The command uses `setpos` for your starting position and `setang` for your view. `setpos` leaves your noclip setting alone. Use the practice grenade trajectory preview to check the throw.

The launch boundaries use the compiled Mirage callout footprints and walkable height bands. Pit and Tetris add more specific regions based on the map geometry.

## Physics model

The simulator targets CS2 build 1.42.0.1 (source revision 11268945). Addresses refer to its Windows `server.dll` at image base `0x180000000`.

| Evidence | Implemented rule |
| --- | --- |
| Throw calculation at `0x1809B1B10` and local `scripts/weapons.vdata_c` | Pitch correction, 675 units/s before strength scaling, strength-dependent origin height, a 16-unit muzzle sweep, and 1.25× inherited player velocity. |
| Jump scheduling at `0x180AE3FCB`, capture at `0x180AC2266`, and read at `0x180AC37E0` | CS2 schedules the throw snapshot about 100 ms after takeoff and can reuse that pose during the following 0.20 s. Ground steps and crouch transitions use cached motion profiles. |
| Projectile bounce at `0x1809CB4F0` | 0.45 elasticity, low-speed stops on eligible sloped contacts, high-speed ground rebound damping, and breakable passthrough. |
| Smoke think at `0x1809D18C0` | Deploy after slowing to at most 0.1 units/s and at least 1.188 s in flight. The offline search allows flights up to 16 s. |
| HE/flash creation and shared think at `0x1809B4CA0` | The shared 1.5 s fuse is checked every 13 ticks and detonates at tick 104 in the model. |
| Fire grenade impact at `0x1809B0F20` and detonation at `0x1809B5200` | Molotov and incendiary use a 30° impact slope limit, a 2.0 s base air timer, and a ground trace to place the fire. |

The search reuses the map's bounding-volume hierarchy, samples walkable positions within the launch zone, and refines the strongest candidates on background workers. For jump throws, it samples one tick of uncertainty around CS2’s delayed snapshot and ranks by the largest simulated miss. Player movement, input timing, and round-dependent collision can affect reproduction in CS2.
