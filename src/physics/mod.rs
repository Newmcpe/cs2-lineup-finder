mod collision;

use std::{fmt, sync::LazyLock};

use crate::map::ContactKind;
use bevy::math::Vec3;

use collision::CollisionLayer;
pub use collision::CollisionWorld;

pub(crate) const GRENADE_GRAVITY: f32 = 320.0;
pub(crate) const GRENADE_THROW_SPEED: f32 = 675.0;
const PLAYER_GRAVITY: f32 = 800.0;
const PLAYER_JUMP_IMPULSE: f32 = 301.99338;
const PLAYER_ACCELERATION: f32 = 5.5;
const PLAYER_FRICTION: f32 = 5.2;
const PLAYER_STOP_SPEED: f32 = 80.0;
const PLAYER_MAX_SPEED: f32 = 245.0;
const FORWARD_JUMP_AIR_SPEED: f32 = 30.0;
const PLAYER_VELOCITY_INHERITANCE: f32 = 1.25;
const STANDING_EYE_HEIGHT: f32 = 64.0;
const CROUCH_EYE_HEIGHT: f32 = 46.0;
const PLAYER_DUCK_RATE: f32 = 8.0 * 0.8;
const TIME_STEP: f32 = 1.0 / 64.0;
const JUMP_SNAPSHOT_DELAY: f32 = 0.10;
const AIR_STEPS: usize = 4;
const GRENADE_HALF_SIZE: Vec3 = Vec3::splat(2.02);
const BOUNCE_ELASTICITY: f32 = 0.45;
const CLIP_VELOCITY_BIAS: f32 = 0.03125;
const PROJECTILE_CONTACT_NUDGE: f32 = 0.001;
const STOP_SPEED_SQUARED: f32 = 20.0 * 20.0;
const FAST_FLOOR_REBOUND_SQUARED: f32 = 96_000.0;
const IMPACT_SLOPE_Z: f32 = 0.866_025_4;
const BREAKABLE_IMPACT_DAMAGE: f32 = 10.0;
const BREAKABLE_PASSTHROUGH_SCALE: f32 = 0.4;
const MIN_SMOKE_AGE: f32 = 1.188;
const SMOKE_REST_SPEED: f32 = 0.1;
const FIRE_STATIONARY_DELAY: f32 = 0.5 + TIME_STEP;
const COLLISION_SKIN: f32 = 0.03125;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Grenade {
    Smoke,
    Flash,
    He,
    Molotov,
    Incendiary,
}

impl Grenade {
    pub const ALL: [Self; 5] = [
        Self::Smoke,
        Self::Flash,
        Self::He,
        Self::Molotov,
        Self::Incendiary,
    ];

    pub(crate) fn air_time_limit(self) -> f32 {
        match self {
            Self::Smoke => 16.0,
            // A nominal 1.5 s fuse is tested strictly every 13 server ticks.
            Self::Flash | Self::He => 104.0 * TIME_STEP,
            Self::Molotov | Self::Incendiary => 2.0 + TIME_STEP,
        }
    }

    fn ignites_on_impact(self) -> bool {
        matches!(self, Self::Molotov | Self::Incendiary)
    }
}

impl fmt::Display for Grenade {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Smoke => "Smoke",
            Self::Flash => "Flashbang",
            Self::He => "HE grenade",
            Self::Molotov => "Molotov",
            Self::Incendiary => "Incendiary",
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ThrowStyle {
    Standing,
    Walking,
    Running,
    Crouching,
    CrouchWalking,
    CrouchTransition,
    Jumping,
    ForwardJump,
    WalkingJump,
    RunningJump,
}

impl ThrowStyle {
    pub const ALL: [Self; 10] = [
        Self::Standing,
        Self::Walking,
        Self::Running,
        Self::Crouching,
        Self::CrouchWalking,
        Self::CrouchTransition,
        Self::Jumping,
        Self::ForwardJump,
        Self::WalkingJump,
        Self::RunningJump,
    ];

    pub(crate) fn timings(self) -> &'static [ThrowTiming] {
        match self {
            Self::Standing | Self::Crouching => &[ThrowTiming::Normal],
            _ => &[ThrowTiming::Early, ThrowTiming::Normal, ThrowTiming::Late],
        }
    }

    pub(crate) fn is_crouched(self) -> bool {
        matches!(self, Self::Crouching | Self::CrouchWalking)
    }

    pub(crate) fn is_jump(self) -> bool {
        matches!(
            self,
            Self::Jumping | Self::ForwardJump | Self::WalkingJump | Self::RunningJump
        )
    }

    fn half_hull(self) -> Vec3 {
        let half_height = if self.is_crouched() { 27.0 } else { 36.0 };
        Vec3::new(16.0, 16.0, half_height)
    }

    pub(crate) fn motion(self, timing: ThrowTiming) -> PlayerMotion {
        static PROFILES: LazyLock<[[PlayerMotion; 3]; ThrowStyle::ALL.len()]> =
            LazyLock::new(|| {
                ThrowStyle::ALL.map(|style| {
                    [ThrowTiming::Early, ThrowTiming::Normal, ThrowTiming::Late]
                        .map(|timing| style.integrate_motion(timing))
                })
            });
        PROFILES[self as usize][timing as usize]
    }

    fn integrate_motion(self, timing: ThrowTiming) -> PlayerMotion {
        let ground_seconds = match self {
            Self::Walking | Self::Running | Self::CrouchWalking => timing.select(0.10, 0.20, 0.30),
            Self::WalkingJump | Self::RunningJump => timing.select(0.12, 0.20, 0.28),
            _ => 0.0,
        };
        let duck_seconds = if self == Self::CrouchTransition {
            TIME_STEP * timing.select(3.0, 5.0, 8.0)
        } else {
            0.0
        };
        let duck_amount = if self.is_crouched() {
            1.0
        } else {
            (duck_seconds * PLAYER_DUCK_RATE).clamp(0.0, 1.0)
        };
        let duck_eye_fraction = duck_amount * duck_amount * (3.0 - 2.0 * duck_amount);
        let eye_height =
            STANDING_EYE_HEIGHT + (CROUCH_EYE_HEIGHT - STANDING_EYE_HEIGHT) * duck_eye_fraction;
        let max_speed = match self {
            Self::Walking | Self::WalkingJump => PLAYER_MAX_SPEED * 0.52,
            Self::CrouchWalking => PLAYER_MAX_SPEED * 0.34,
            _ => PLAYER_MAX_SPEED,
        };
        let (run_distance, speed) = integrate_ground(ground_seconds, max_speed);
        // Simultaneous forward and jump reaches the air wish-speed cap in
        // the first airborne tick. The Window demos sustain this speed.
        let forward_speed = if self == Self::ForwardJump {
            FORWARD_JUMP_AIR_SPEED
        } else {
            speed
        };
        let motion = PlayerMotion {
            ground_seconds,
            duck_seconds,
            eye_height,
            run_distance,
            jump_distance: 0.0,
            jump_height: 0.0,
            inherited_forward: forward_speed * PLAYER_VELOCITY_INHERITANCE,
            inherited_up: 0.0,
        };
        if self.is_jump() {
            motion.at_jump_snapshot(timing.select(0.25, 0.5, 0.75))
        } else {
            motion
        }
    }

    pub(crate) fn instruction(self, strength: ThrowStrength, timing: ThrowTiming) -> String {
        let buttons = match strength {
            ThrowStrength::Primary => "Mouse1",
            ThrowStrength::Mixed => "Mouse1 and Mouse2 together",
            ThrowStrength::Secondary => "Mouse2",
        };
        let motion = self.motion(timing);
        match self {
            Self::Standing => format!("Stand still. Hold then release {buttons}."),
            Self::Crouching => {
                format!("Hold crouch until fully lowered. Hold then release {buttons}.")
            }
            Self::CrouchTransition => format!(
                "Prime the grenade standing still. Begin crouching and release {buttons} about {:.0} ms after pressing crouch.",
                motion.duck_seconds * 1000.0
            ),
            Self::Walking | Self::Running | Self::CrouchWalking => {
                let movement = match self {
                    Self::Walking => "Hold Walk + Forward",
                    Self::CrouchWalking => "Hold crouch until fully lowered. Hold Forward",
                    _ => "Hold Forward",
                };
                format!(
                    "Prime the grenade. {movement} from rest for {:.0} ms, then release {buttons} while moving.",
                    motion.ground_seconds * 1000.0
                )
            }
            Self::Jumping => {
                format!(
                    "Prime the grenade. Jump from a standstill and release {buttons} immediately after pressing jump, in one motion."
                )
            }
            Self::ForwardJump => format!(
                "Prime the grenade while standing still. Press W and jump together, then immediately release {buttons}. Hold W until the grenade leaves your hand."
            ),
            Self::WalkingJump | Self::RunningJump => {
                let movement = if self == Self::WalkingJump {
                    "Hold Walk + Forward"
                } else {
                    "Hold Forward"
                };
                format!(
                    "Prime the grenade. {movement} from rest for {:.0} ms, jump, and release {buttons} immediately after pressing jump.",
                    motion.ground_seconds * 1000.0
                )
            }
        }
    }
}

impl fmt::Display for ThrowStyle {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Standing => "Standing",
            Self::Walking => "Walking",
            Self::Running => "Running",
            Self::Crouching => "Crouching",
            Self::CrouchWalking => "Crouch + move",
            Self::CrouchTransition => "Crouch transition",
            Self::Jumping => "Jump throw",
            Self::ForwardJump => "W + jump",
            Self::WalkingJump => "Walk + jump",
            Self::RunningJump => "Run + jump",
        })
    }
}

fn integrate_ground(seconds: f32, wish_speed: f32) -> (f32, f32) {
    let mut remaining = seconds;
    let mut speed = 0.0_f32;
    let mut distance = 0.0;
    while remaining > 0.0 {
        let step = remaining.min(TIME_STEP);
        if speed >= 0.1 {
            let control = speed.max(PLAYER_STOP_SPEED);
            speed = (speed - control * PLAYER_FRICTION * step).max(0.0);
        }
        speed = (speed + PLAYER_ACCELERATION * wish_speed * step).min(wish_speed);
        distance += speed * step;
        remaining -= step;
    }
    (distance, speed)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ThrowStrength {
    Primary,
    Mixed,
    Secondary,
}

impl ThrowStrength {
    pub const ALL: [Self; 3] = [Self::Primary, Self::Mixed, Self::Secondary];

    fn scale(self) -> f32 {
        match self {
            Self::Primary => 1.0,
            Self::Mixed => 0.5,
            Self::Secondary => 0.0,
        }
    }

    pub(crate) fn speed(self) -> f32 {
        GRENADE_THROW_SPEED * (self.scale() * 0.7 + 0.3)
    }
}

impl fmt::Display for ThrowStrength {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Primary => "Left click",
            Self::Mixed => "Left + right click",
            Self::Secondary => "Right click",
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ThrowTiming {
    Early,
    Normal,
    Late,
}

impl ThrowTiming {
    fn select(self, early: f32, normal: f32, late: f32) -> f32 {
        match self {
            Self::Early => early,
            Self::Normal => normal,
            Self::Late => late,
        }
    }
}

impl fmt::Display for ThrowTiming {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Early => "Early",
            Self::Normal => "Normal",
            Self::Late => "Late",
        })
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct PlayerMotion {
    ground_seconds: f32,
    duck_seconds: f32,
    eye_height: f32,
    run_distance: f32,
    jump_distance: f32,
    jump_height: f32,
    pub inherited_forward: f32,
    pub inherited_up: f32,
}

impl PlayerMotion {
    pub(crate) fn at_jump_snapshot(self, phase: f32) -> Self {
        // Movement marks the snapshot pending for 100 ms after jump input and
        // saves the simulated pawn pose when it reaches that timestamp.
        self.at_takeoff_phase(JUMP_SNAPSHOT_DELAY / TIME_STEP + phase - 0.5)
    }

    pub(crate) fn at_takeoff_phase(self, phase: f32) -> Self {
        let seconds = phase * TIME_STEP;
        // The effective airborne trajectory includes the half-tick gravity
        // loss observed when reconstructing the sampled pawn state from demos.
        let takeoff_speed = PLAYER_JUMP_IMPULSE - PLAYER_GRAVITY * TIME_STEP * 0.5;
        Self {
            jump_distance: self.inherited_forward / PLAYER_VELOCITY_INHERITANCE * seconds,
            jump_height: takeoff_speed * seconds - 0.5 * PLAYER_GRAVITY * seconds * seconds,
            inherited_up: (takeoff_speed - PLAYER_GRAVITY * seconds) * PLAYER_VELOCITY_INHERITANCE,
            ..self
        }
    }

    pub(crate) fn forward_distance(self) -> f32 {
        self.run_distance + self.jump_distance
    }

    pub(crate) fn release_height(self, strength: ThrowStrength) -> f32 {
        self.jump_height + self.eye_height + strength.scale() * 12.0 - 12.0
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Throw {
    pub grenade: Grenade,
    pub style: ThrowStyle,
    pub strength: ThrowStrength,
    pub timing: ThrowTiming,
    pub pitch: f32,
    pub yaw: f32,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Release {
    eye: Vec3,
    hull_center: Vec3,
    direction: Vec3,
    velocity: Vec3,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Outcome {
    pub endpoint: Vec3,
    pub flight_seconds: f32,
    pub bounces: usize,
}

impl CollisionWorld {
    pub(crate) fn settle_feet(&self, ground: Vec3, style: ThrowStyle) -> Option<Vec3> {
        let hull = style.half_hull();
        let center = ground + Vec3::Z * hull.z;
        let high = center + Vec3::Z * 19.0;
        let low = center - Vec3::Z * 1.0;
        let hit = self.sweep(high, low, hull, CollisionLayer::Player)?;
        if hit.normal.z < 0.7 {
            return None;
        }
        let resting = high.lerp(low, hit.fraction) + Vec3::Z * COLLISION_SKIN;
        (!self.intersects(resting, hull, CollisionLayer::Player))
            .then_some(resting - Vec3::Z * hull.z)
    }

    pub(crate) fn player_release(
        &self,
        start: Vec3,
        style: ThrowStyle,
        timing: ThrowTiming,
        yaw: f32,
    ) -> Option<Release> {
        self.release_with_motion(start, style, yaw, style.motion(timing))
    }

    pub(crate) fn release_with_motion(
        &self,
        start: Vec3,
        style: ThrowStyle,
        yaw: f32,
        motion: PlayerMotion,
    ) -> Option<Release> {
        let (sine, cosine) = yaw.to_radians().sin_cos();
        let direction = Vec3::new(cosine, sine, 0.0);
        let hull = style.half_hull();
        let center_offset = Vec3::Z * hull.z;
        let walking_steps = (motion.run_distance / 14.0).ceil() as usize;
        let mut feet = start;
        for step in 1..=walking_steps {
            let xy = start + direction * (motion.run_distance * step as f32 / walking_steps as f32);
            let floor = self.ground_below(xy.with_z(feet.z + 18.0), 36.0)?;
            let next = self.settle_feet(floor, style)?;
            if (next.z - feet.z).abs() > 18.0 {
                return None;
            }
            let top = feet.z.max(next.z) + hull.z + COLLISION_SKIN;
            let previous_center = feet + center_offset;
            let raised_center = previous_center.with_z(top);
            if self
                .sweep(previous_center, raised_center, hull, CollisionLayer::Player)
                .is_some()
                || self
                    .sweep(
                        raised_center,
                        next.with_z(top),
                        hull,
                        CollisionLayer::Player,
                    )
                    .is_some()
            {
                return None;
            }
            feet = next;
        }

        let release = feet + direction * motion.jump_distance + Vec3::Z * motion.jump_height;
        if release != feet
            && self
                .sweep(
                    feet + center_offset,
                    release + center_offset,
                    hull,
                    CollisionLayer::Player,
                )
                .is_some()
        {
            return None;
        }
        let hull_center = release + center_offset;
        if self.intersects(hull_center, GRENADE_HALF_SIZE, CollisionLayer::Grenade) {
            return None;
        }
        Some(Release {
            eye: release + Vec3::Z * motion.eye_height,
            hull_center,
            direction,
            velocity: direction * motion.inherited_forward + Vec3::Z * motion.inherited_up,
        })
    }

    pub(crate) fn launch(&self, release: Release, throw: Throw) -> (Vec3, Vec3) {
        let throw_pitch = throw.pitch - (90.0 - throw.pitch.abs()) * (10.0 / 90.0);
        let (pitch_sine, pitch_cosine) = throw_pitch.to_radians().sin_cos();
        let aim = release.direction * pitch_cosine - Vec3::Z * pitch_sine;
        let eye = release.eye + Vec3::Z * (throw.strength.scale() * 12.0 - 12.0);
        let spawn_end = eye + aim * 16.0;
        let spawn_hit = self.sweep(
            release.hull_center,
            spawn_end,
            GRENADE_HALF_SIZE,
            CollisionLayer::Grenade,
        );
        let position = spawn_hit.map_or(spawn_end, |hit| {
            release.hull_center.lerp(spawn_end, hit.fraction)
        });
        let velocity = aim * throw.strength.speed() + release.velocity;
        (position, velocity)
    }

    pub(crate) fn simulate(
        &self,
        release: Release,
        throw: Throw,
        observe: impl FnMut(Vec3),
    ) -> Option<Outcome> {
        let (position, velocity) = self.launch(release, throw);
        self.simulate_projectile(position, velocity, throw.grenade, observe)
    }

    pub(crate) fn simulate_projectile(
        &self,
        mut position: Vec3,
        mut velocity: Vec3,
        grenade: Grenade,
        mut observe: impl FnMut(Vec3),
    ) -> Option<Outcome> {
        let limit = grenade.air_time_limit();
        let mut elapsed = 0.0;
        let mut bounces = 0;
        let mut check_open_air_at = 0.0;
        let mut breakables = BreakableState::default();
        let smoke = grenade == Grenade::Smoke;
        observe(position);

        while elapsed < limit {
            if smoke
                && elapsed >= MIN_SMOKE_AGE
                && velocity.length_squared() <= SMOKE_REST_SPEED.powi(2)
            {
                return Some(Outcome {
                    endpoint: position,
                    flight_seconds: elapsed,
                    bounces,
                });
            }
            let air_time = TIME_STEP * AIR_STEPS as f32;
            let smoke_could_pause = smoke
                && elapsed + air_time >= MIN_SMOKE_AGE
                && velocity.truncate().length_squared() <= SMOKE_REST_SPEED.powi(2)
                && velocity.z >= -SMOKE_REST_SPEED
                && velocity.z - GRENADE_GRAVITY * air_time <= SMOKE_REST_SPEED;
            if !smoke_could_pause && elapsed >= check_open_air_at && elapsed + air_time <= limit {
                let end = advance_projectile(position, velocity, air_time);
                let apex_time = (velocity.z / GRENADE_GRAVITY).clamp(0.0, air_time);
                let apex_z = advance_projectile(position, velocity, apex_time).z;
                // A clear arc's bounds certify all of the enclosed fixed steps at once.
                if !self.may_contact_arc(
                    position,
                    end,
                    apex_z,
                    GRENADE_HALF_SIZE + Vec3::splat(0.01),
                ) {
                    for _ in 0..AIR_STEPS {
                        position = advance_projectile(position, velocity, TIME_STEP);
                        velocity.z -= GRENADE_GRAVITY * TIME_STEP;
                        observe(position);
                    }
                    elapsed += air_time;
                    continue;
                }
                check_open_air_at = elapsed + 2.0 * TIME_STEP;
            }
            let mut remaining = TIME_STEP.min(limit - elapsed);
            for _ in 0..4 {
                let end = advance_projectile(position, velocity, remaining);
                let Some(hit) = self.sweep_matching(
                    position,
                    end,
                    GRENADE_HALF_SIZE,
                    CollisionLayer::Grenade,
                    |contact| breakables.intact(contact),
                ) else {
                    position = end;
                    velocity.z -= GRENADE_GRAVITY * remaining;
                    elapsed += remaining;
                    break;
                };
                let contact = position.lerp(end, hit.fraction);
                let flight_step = remaining * hit.fraction;
                elapsed += flight_step;
                remaining -= flight_step;
                velocity.z -= GRENADE_GRAVITY * flight_step;
                if breakables.damage(hit.contact) {
                    velocity.z -= GRENADE_GRAVITY * remaining;
                    velocity *= BREAKABLE_PASSTHROUGH_SCALE;
                    position = contact;
                    observe(position);
                    elapsed += remaining;
                    break;
                }
                if grenade.ignites_on_impact()
                    && hit.normal.z >= IMPACT_SLOPE_Z
                    && !matches!(
                        hit.contact,
                        ContactKind::Breakable { .. } | ContactKind::Ladder
                    )
                {
                    let endpoint = self.fire_start_surface(contact, &breakables)?;
                    observe(contact);
                    observe(endpoint);
                    return Some(Outcome {
                        endpoint,
                        flight_seconds: elapsed,
                        bounces,
                    });
                }

                position = contact + hit.normal * PROJECTILE_CONTACT_NUDGE;
                observe(contact);
                bounces += 1;
                let clip = (-2.0 * velocity.dot(hit.normal)).max(0.0) + CLIP_VELOCITY_BIAS;
                velocity = (velocity + hit.normal * clip) * BOUNCE_ELASTICITY;
                let speed_squared = velocity.length_squared();
                let static_support =
                    matches!(hit.contact, ContactKind::Solid | ContactKind::GrenadeClip);
                if static_support && hit.normal.z > 0.1 && speed_squared < STOP_SPEED_SQUARED {
                    let rest_tick = (elapsed / TIME_STEP).ceil() * TIME_STEP;
                    let (endpoint, flight_seconds) = match grenade {
                        Grenade::Smoke => (
                            contact,
                            rest_tick.max((MIN_SMOKE_AGE / TIME_STEP).ceil() * TIME_STEP),
                        ),
                        Grenade::Flash | Grenade::He => (contact, limit),
                        Grenade::Molotov | Grenade::Incendiary => (
                            self.fire_start_surface(contact, &breakables)?,
                            (rest_tick + FIRE_STATIONARY_DELAY).min(limit),
                        ),
                    };
                    observe(endpoint);
                    return Some(Outcome {
                        endpoint,
                        flight_seconds,
                        bounces,
                    });
                }
                if static_support
                    && hit.normal.z > 0.7
                    && speed_squared > FAST_FLOOR_REBOUND_SQUARED
                {
                    let perpendicular = velocity.dot(hit.normal) / speed_squared.sqrt();
                    if perpendicular > 0.5 {
                        velocity *= 1.5 - perpendicular;
                    }
                }
                if remaining <= f32::EPSILON {
                    break;
                }
            }
            // Persistent zero-time contacts indicate a trapped hull in contradictory faces.
            if bounces > 64 {
                return None;
            }
            observe(position);
        }

        match grenade {
            Grenade::Flash | Grenade::He => Some(Outcome {
                endpoint: position,
                flight_seconds: elapsed,
                bounces,
            }),
            Grenade::Molotov | Grenade::Incendiary => {
                let endpoint = self.fire_start_surface(position, &breakables)?;
                observe(endpoint);
                Some(Outcome {
                    endpoint,
                    flight_seconds: elapsed,
                    bounces,
                })
            }
            Grenade::Smoke => None,
        }
    }

    fn fire_start_surface(&self, position: Vec3, breakables: &BreakableState) -> Option<Vec3> {
        let above = position + 10.0 * Vec3::Z;
        let below = position - 128.0 * Vec3::Z;
        let hit = self.sweep_matching(
            above,
            below,
            Vec3::ZERO,
            CollisionLayer::FireGround,
            |contact| breakables.intact(contact),
        )?;
        Some(above.lerp(below, hit.fraction))
    }
}

#[derive(Debug, Default)]
struct BreakableState {
    health: Vec<(u32, f32)>,
}

impl BreakableState {
    fn intact(&self, contact: ContactKind) -> bool {
        match contact {
            ContactKind::Breakable { entity, .. } => self
                .health
                .iter()
                .all(|&(tracked, health)| tracked != entity || health > 0.0),
            _ => true,
        }
    }

    fn damage(&mut self, contact: ContactKind) -> bool {
        let ContactKind::Breakable { entity, health } = contact else {
            return false;
        };
        if let Some((_, health)) = self
            .health
            .iter_mut()
            .find(|(tracked, _)| *tracked == entity)
        {
            *health -= BREAKABLE_IMPACT_DAMAGE;
            return *health <= 0.0;
        }
        let health = health - BREAKABLE_IMPACT_DAMAGE;
        self.health.push((entity, health));
        health <= 0.0
    }
}

fn advance_projectile(position: Vec3, velocity: Vec3, time: f32) -> Vec3 {
    position + velocity * time - Vec3::Z * (0.5 * GRENADE_GRAVITY * time * time)
}

#[cfg(test)]
mod projectile_tests {
    use crate::map::{MapGeometry, MapTriangle};

    use super::*;

    #[test]
    fn jump_release_uses_the_delayed_pawn_snapshot() {
        let motion = ThrowStyle::Jumping.motion(ThrowTiming::Normal);
        let pawn_velocity = motion.inherited_up / PLAYER_VELOCITY_INHERITANCE;
        assert!((pawn_velocity - 216.0).abs() < 1.0);
        assert!((motion.jump_height - 25.54).abs() < 0.15);
    }

    #[test]
    fn forward_jump_uses_the_recorded_air_speed_from_rest() {
        let motion = ThrowStyle::ForwardJump.motion(ThrowTiming::Normal);
        assert_eq!(motion.ground_seconds, 0.0);
        assert_eq!(motion.inherited_forward, 37.5);
        assert!((motion.forward_distance() - 3.0).abs() < 0.01);
    }

    #[test]
    fn fire_can_start_below_airborne_projectile_only_within_its_ground_trace() {
        let world = CollisionWorld::new(&MapGeometry {
            name: String::from("test ground"),
            triangles: vec![MapTriangle {
                vertices: [
                    Vec3::new(-10.0, -10.0, 0.0),
                    Vec3::new(10.0, -10.0, 0.0),
                    Vec3::new(0.0, 10.0, 0.0),
                ],
                surface: String::from("default"),
                contact: ContactKind::Solid,
            }],
            player_clip: Vec::new(),
            player_excluded: Vec::new(),
            spawn_points: Vec::new(),
            navigation: Vec::new(),
        });
        let breakables = BreakableState::default();
        let surface = world
            .fire_start_surface(Vec3::Z * 80.0, &breakables)
            .expect("ground is within the fire trace");
        assert!(surface.length_squared() < 0.0001);
        assert!(
            world
                .fire_start_surface(Vec3::Z * 129.0, &breakables)
                .is_none()
        );
    }

    #[test]
    fn destroying_one_breakable_only_removes_that_entity_for_this_trajectory() {
        let shutter = ContactKind::Breakable {
            entity: 1,
            health: 1.0,
        };
        let window = ContactKind::Breakable {
            entity: 2,
            health: 15.0,
        };
        let mut breakables = BreakableState::default();
        assert!(breakables.damage(shutter));
        assert!(!breakables.intact(shutter));
        assert!(!breakables.damage(window));
        assert!(breakables.intact(window));
        assert!(breakables.damage(window));
        assert!(BreakableState::default().intact(shutter));
    }
}
