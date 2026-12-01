use std::collections::HashMap;
use std::fmt;
use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread::{self, JoinHandle};

use bevy::math::Vec3;

use crate::map::zones::StartZone;
use crate::physics::{
    CollisionWorld, GRENADE_GRAVITY, Grenade, Outcome, PlayerMotion, Throw, ThrowStrength,
    ThrowStyle, ThrowTiming,
};

const LINEUP_COUNT: usize = 5;
const REFINEMENT_BUDGET: usize = 48;
const ZONE_START_BUDGET: usize = 176;
const MAX_WORKERS: usize = 8;
const JUMP_SNAPSHOT_PHASES: [f32; 9] = [0.0, 1.0, 0.75, 0.25, 0.5, 0.125, 0.875, 0.375, 0.625];

#[derive(Debug, Clone, Copy)]
pub struct SearchRequest {
    pub target: Vec3,
    pub zone: StartZone,
    pub exact_start: Option<Vec3>,
    pub grenade: Grenade,
    pub style: Option<ThrowStyle>,
    pub strength: Option<ThrowStrength>,
}

#[derive(Debug)]
pub struct Lineup {
    pub start: Vec3,
    pub endpoint: Vec3,
    pub trajectory: Vec<Vec3>,
    pub deviation: f32,
    pub pitch: f32,
    pub yaw: f32,
    pub style: ThrowStyle,
    pub strength: ThrowStrength,
    pub timing: ThrowTiming,
    pub grenade: Grenade,
    pub bounces: usize,
    pub flight_seconds: f32,
    pub instruction: String,
}

impl Lineup {
    pub fn command(&self) -> String {
        // The exact variants can enable noclip or tilt the player model.
        format!(
            "setpos {:.3} {:.3} {:.3}; setang {:.3} {:.3} 0",
            self.start.x, self.start.y, self.start.z, self.pitch, self.yaw
        )
    }
}

#[derive(Debug, Clone, Copy)]
pub struct SearchProgress {
    pub completed: usize,
    pub total: usize,
}

impl SearchProgress {
    pub fn fraction(self) -> f32 {
        (self.completed as f32 / self.total.max(1) as f32).clamp(0.0, 1.0)
    }
}

#[derive(Debug)]
pub enum SearchError {
    Cancelled,
    InvalidTarget,
    ExactStartOutsideZone(StartZone),
    ExactStartUnavailable,
    CannotStartWorker(io::Error),
    WorkerPanicked,
}

impl fmt::Display for SearchError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cancelled => formatter.write_str("Search cancelled"),
            Self::InvalidTarget => formatter.write_str("The target coordinates are invalid"),
            Self::ExactStartOutsideZone(zone) => {
                write!(formatter, "The exact start must be inside {zone}")
            }
            Self::ExactStartUnavailable => {
                formatter.write_str("Choose walkable ground with room for the selected throw style")
            }
            Self::CannotStartWorker(error) => {
                write!(formatter, "Could not start a search worker ({error})")
            }
            Self::WorkerPanicked => formatter.write_str("A search worker exited unexpectedly"),
        }
    }
}

impl std::error::Error for SearchError {}

pub(crate) fn resolve_exact_start(
    world: &CollisionWorld,
    zone: StartZone,
    clicked: Vec3,
) -> Result<Vec3, SearchError> {
    if !clicked.is_finite() {
        return Err(SearchError::ExactStartUnavailable);
    }
    let ground = world
        .ground_below(clicked + Vec3::Z * 12.0, 24.0)
        .ok_or(SearchError::ExactStartUnavailable)?;
    if !zone.contains(ground) {
        return Err(SearchError::ExactStartOutsideZone(zone));
    }
    let has_room = [ThrowStyle::Standing, ThrowStyle::Crouching]
        .into_iter()
        .any(|style| {
            world
                .settle_feet(ground, style)
                .is_some_and(|feet| zone.contains(feet))
        });
    has_room
        .then_some(ground)
        .ok_or(SearchError::ExactStartUnavailable)
}

#[derive(Debug, Default)]
struct JobState {
    cancelled: AtomicBool,
    completed: AtomicUsize,
    total: AtomicUsize,
}

impl JobState {
    fn check(&self) -> Result<(), SearchError> {
        if self.cancelled.load(Ordering::Relaxed) {
            Err(SearchError::Cancelled)
        } else {
            Ok(())
        }
    }

    fn advance(&self) {
        self.completed.fetch_add(1, Ordering::Relaxed);
    }
}

#[derive(Debug)]
pub struct SearchJob {
    state: Arc<JobState>,
    worker: Option<JoinHandle<Result<Vec<Lineup>, SearchError>>>,
}

impl SearchJob {
    pub fn spawn(world: Arc<CollisionWorld>, request: SearchRequest) -> io::Result<Self> {
        let state = Arc::new(JobState::default());
        let worker_state = Arc::clone(&state);
        let worker = thread::Builder::new()
            .name("lineup-search".into())
            .spawn(move || solve(&world, request, &worker_state))?;
        Ok(Self {
            state,
            worker: Some(worker),
        })
    }

    pub fn progress(&self) -> SearchProgress {
        SearchProgress {
            completed: self.state.completed.load(Ordering::Relaxed),
            total: self.state.total.load(Ordering::Relaxed),
        }
    }

    pub fn cancel(&self) {
        self.state.cancelled.store(true, Ordering::Relaxed);
    }

    pub fn try_result(&mut self) -> Option<Result<Vec<Lineup>, SearchError>> {
        if !self.worker.as_ref()?.is_finished() {
            return None;
        }
        self.worker
            .take()
            .map(|worker| worker.join().map_err(|_| SearchError::WorkerPanicked)?)
    }
}

impl Drop for SearchJob {
    fn drop(&mut self) {
        self.cancel();
    }
}

#[derive(Debug, Clone, Copy)]
struct Start {
    standing: Option<Vec3>,
    crouching: Option<Vec3>,
}

#[derive(Debug, Clone, Copy)]
struct Variant {
    style: ThrowStyle,
    timing: ThrowTiming,
    motion: PlayerMotion,
}

#[derive(Debug, Clone, Copy)]
struct Candidate {
    start: Vec3,
    throw: Throw,
    outcome: Outcome,
    distance_squared: f32,
}

impl Candidate {
    fn evaluate(world: &CollisionWorld, target: Vec3, start: Vec3, throw: Throw) -> Option<Self> {
        let release = world.player_release(start, throw.style, throw.timing, throw.yaw)?;
        let outcome = world.simulate(release, throw, |_| {})?;
        let distance_squared = outcome.endpoint.distance_squared(target);
        distance_squared.is_finite().then_some(Self {
            start,
            throw,
            outcome,
            distance_squared,
        })
    }

    fn compare(left: &Self, right: &Self) -> std::cmp::Ordering {
        left.distance_squared
            .total_cmp(&right.distance_squared)
            .then(left.outcome.bounces.cmp(&right.outcome.bounces))
            .then(left.start.x.total_cmp(&right.start.x))
            .then(left.start.y.total_cmp(&right.start.y))
            .then(left.start.z.total_cmp(&right.start.z))
            .then(left.throw.pitch.total_cmp(&right.throw.pitch))
            .then(left.throw.yaw.total_cmp(&right.throw.yaw))
    }

    fn similar(self, other: Self, start_threshold: f32, angle_threshold: f32) -> bool {
        self.start.distance_squared(other.start) < start_threshold * start_threshold
            && (self.throw.pitch - other.throw.pitch).abs() < angle_threshold
            && normalized_yaw(self.throw.yaw - other.throw.yaw).abs() < angle_threshold
    }

    fn score_jump_snapshot(
        mut self,
        world: &CollisionWorld,
        target: Vec3,
        ceiling: f32,
    ) -> Option<Self> {
        if !self.throw.style.is_jump() {
            return Some(self);
        }
        let motion = self.throw.style.motion(self.throw.timing);
        for phase in JUMP_SNAPSHOT_PHASES {
            let release = world.release_with_motion(
                self.start,
                self.throw.style,
                self.throw.yaw,
                motion.at_jump_snapshot(phase),
            )?;
            let outcome = world.simulate(release, self.throw, |_| {})?;
            self.distance_squared = self
                .distance_squared
                .max(outcome.endpoint.distance_squared(target));
            if self.distance_squared > ceiling {
                return None;
            }
        }
        Some(self)
    }

    fn into_lineup(self, world: &CollisionWorld) -> Option<Lineup> {
        let Throw {
            grenade,
            style,
            strength,
            timing,
            pitch,
            yaw,
        } = self.throw;
        let release = world.player_release(self.start, style, timing, yaw)?;
        let mut trajectory = Vec::new();
        let outcome = world.simulate(release, self.throw, |point| trajectory.push(point))?;
        if trajectory
            .last()
            .is_none_or(|point| *point != outcome.endpoint)
        {
            trajectory.push(outcome.endpoint);
        }
        Some(Lineup {
            start: self.start,
            endpoint: outcome.endpoint,
            trajectory,
            deviation: self.distance_squared.sqrt(),
            pitch,
            yaw,
            style,
            strength,
            timing,
            grenade,
            bounces: outcome.bounces,
            flight_seconds: outcome.flight_seconds,
            instruction: style.instruction(strength, timing),
        })
    }
}

fn normalized_yaw(yaw: f32) -> f32 {
    (yaw + 180.0).rem_euclid(360.0) - 180.0
}

fn solve(
    world: &CollisionWorld,
    request: SearchRequest,
    state: &JobState,
) -> Result<Vec<Lineup>, SearchError> {
    if !request.target.is_finite() {
        return Err(SearchError::InvalidTarget);
    }
    if request.exact_start.is_some_and(|point| !point.is_finite()) {
        return Err(SearchError::ExactStartUnavailable);
    }
    let starts = find_starts(world, request, state)?;
    state
        .total
        .store(starts.len() + REFINEMENT_BUDGET, Ordering::Relaxed);

    let variants = ThrowStyle::ALL
        .into_iter()
        .filter(|&style| request.style.is_none_or(|selected| selected == style))
        .flat_map(|style| {
            style.timings().iter().map(move |&timing| Variant {
                style,
                timing,
                motion: style.motion(timing),
            })
        })
        .collect::<Vec<_>>();

    let coarse = parallel_batches(&starts, |batch| {
        let mut candidates = Vec::with_capacity(batch.len() * 8);
        for start in batch {
            state.check()?;
            coarse_start(world, request, *start, &variants, &mut candidates);
            state.advance();
        }
        Ok(candidates)
    })?;

    let seeds = take_distinct(coarse, REFINEMENT_BUDGET, 30.0, 9.0);
    state
        .completed
        .fetch_add(REFINEMENT_BUDGET - seeds.len(), Ordering::Relaxed);
    let candidates = parallel_batches(&seeds, |batch| {
        let mut candidates = Vec::with_capacity(batch.len() * 2);
        for &seed in batch {
            state.check()?;
            let candidate = refine(world, request, seed, state)?;
            candidates.extend(stabilize_jump(world, request.target, candidate));
            // Keep the original seed as well when refinements from different seeds converge.
            candidates.extend(seed.score_jump_snapshot(world, request.target, f32::INFINITY));
            state.advance();
        }
        Ok(candidates)
    })?;

    state.check()?;
    Ok(take_distinct(candidates, LINEUP_COUNT, 24.0, 6.0)
        .into_iter()
        .filter_map(|candidate| candidate.into_lineup(world))
        .collect())
}

fn stabilize_jump(world: &CollisionWorld, target: Vec3, candidate: Candidate) -> Option<Candidate> {
    let mut best = candidate.score_jump_snapshot(world, target, f32::INFINITY);
    if !candidate.throw.style.is_jump()
        || best.is_some_and(|result| {
            result.distance_squared.sqrt() <= candidate.distance_squared.sqrt() + 8.0
        })
    {
        return best;
    }
    for (pitch_step, yaw_step) in [(1.5, 0.3), (0.5, 0.12)] {
        let anchor = best.unwrap_or(candidate);
        for pitch_offset in [-pitch_step, 0.0, pitch_step] {
            for yaw_offset in [-yaw_step, 0.0, yaw_step] {
                if pitch_offset == 0.0 && yaw_offset == 0.0 {
                    continue;
                }
                let throw = Throw {
                    pitch: (anchor.throw.pitch + pitch_offset).clamp(-89.0, 89.0),
                    yaw: normalized_yaw(anchor.throw.yaw + yaw_offset),
                    ..anchor.throw
                };
                let ceiling = best.map_or(f32::INFINITY, |result| result.distance_squared);
                if let Some(trial) = Candidate::evaluate(world, target, anchor.start, throw)
                    && trial.distance_squared <= ceiling
                    && let Some(scored) = trial.score_jump_snapshot(world, target, ceiling)
                    && best.is_none_or(|result| Candidate::compare(&scored, &result).is_lt())
                {
                    best = Some(scored);
                }
            }
        }
    }
    best
}

fn parallel_batches<T: Sync>(
    items: &[T],
    work: impl Fn(&[T]) -> Result<Vec<Candidate>, SearchError> + Sync,
) -> Result<Vec<Candidate>, SearchError> {
    if items.is_empty() {
        return Ok(Vec::new());
    }
    let workers = thread::available_parallelism().map_or(1, |count| {
        count.get().saturating_sub(1).clamp(1, MAX_WORKERS)
    });
    if workers == 1 || items.len() < 4 {
        return work(items);
    }
    thread::scope(|scope| {
        let chunk_size = items.len().div_ceil(workers);
        let mut handles = Vec::with_capacity(workers);
        for (index, batch) in items.chunks(chunk_size).enumerate() {
            let work = &work;
            handles.push(
                thread::Builder::new()
                    .name(format!("lineup-worker-{index}"))
                    .spawn_scoped(scope, move || work(batch))
                    .map_err(SearchError::CannotStartWorker)?,
            );
        }
        let mut candidates = Vec::new();
        for handle in handles {
            candidates.extend(handle.join().map_err(|_| SearchError::WorkerPanicked)??);
        }
        Ok(candidates)
    })
}

fn take_distinct(
    mut candidates: Vec<Candidate>,
    limit: usize,
    start_threshold: f32,
    angle_threshold: f32,
) -> Vec<Candidate> {
    candidates.sort_unstable_by(Candidate::compare);
    let mut selected = Vec::with_capacity(limit);
    for candidate in candidates {
        if selected
            .iter()
            .all(|&existing| !candidate.similar(existing, start_threshold, angle_threshold))
        {
            selected.push(candidate);
            if selected.len() == limit {
                break;
            }
        }
    }
    selected
}

fn find_starts(
    world: &CollisionWorld,
    request: SearchRequest,
    state: &JobState,
) -> Result<Vec<Start>, SearchError> {
    state.check()?;
    if let Some(point) = request.exact_start {
        let ground = resolve_exact_start(world, request.zone, point)?;
        return settle_start(world, request, ground)
            .map(|start| vec![start])
            .ok_or(SearchError::ExactStartUnavailable);
    }

    let (min, max) = request.zone.bounds();
    let center = min.lerp(max, 0.5);
    let extent = (max - min) * 0.5;
    let scale = (extent.truncate().max_element() / 15.0).clamp(7.0, 32.0);
    let mut cells = HashMap::new();
    let mut add = |point: Vec3| {
        if !request.zone.contains(point) {
            return;
        }
        let offset = (point - center) / scale;
        let key = (
            offset.x.round() as i32,
            offset.y.round() as i32,
            (offset.z * 2.0).round() as i32,
        );
        let cell_center =
            center + Vec3::new(key.0 as f32, key.1 as f32, key.2 as f32 * 0.5) * scale;
        cells
            .entry(key)
            .and_modify(|existing: &mut Vec3| {
                let new = point.distance_squared(cell_center);
                let old = existing.distance_squared(cell_center);
                if new < old || (new == old && point.to_array() < existing.to_array()) {
                    *existing = point;
                }
            })
            .or_insert(point);
    };

    world.visit_ground(center, extent, scale, &mut add);
    let mut points = cells.into_iter().collect::<Vec<_>>();
    points.sort_unstable_by(|(left_key, _), (right_key, _)| {
        cell_order(*left_key)
            .total_cmp(&cell_order(*right_key))
            .then(left_key.cmp(right_key))
    });

    let anchor = request.zone.center();
    let mut starts = Vec::with_capacity(ZONE_START_BUDGET);
    for point in std::iter::once(anchor).chain(
        points
            .into_iter()
            .map(|(_, point)| point)
            .filter(|&point| point != anchor),
    ) {
        state.check()?;
        let Some(ground) = world.ground_below(point + Vec3::Z * 14.0, 54.0) else {
            continue;
        };
        if let Some(start) = settle_start(world, request, ground) {
            starts.push(start);
            if starts.len() == ZONE_START_BUDGET {
                break;
            }
        }
    }
    Ok(starts)
}

fn settle_start(world: &CollisionWorld, request: SearchRequest, ground: Vec3) -> Option<Start> {
    if !request.zone.contains(ground) {
        return None;
    }
    let standing = request
        .style
        .is_none_or(|style| !style.is_crouched())
        .then(|| world.settle_feet(ground, ThrowStyle::Standing))
        .flatten()
        .filter(|&point| request.zone.contains(point));
    let crouching = if request.style.is_none_or(ThrowStyle::is_crouched) {
        standing
            .or_else(|| world.settle_feet(ground, ThrowStyle::Crouching))
            .filter(|&point| request.zone.contains(point))
    } else {
        None
    };
    (standing.is_some() || crouching.is_some()).then_some(Start {
        standing,
        crouching,
    })
}

fn cell_order((x, y, z): (i32, i32, i32)) -> f32 {
    let mut bits = (x as u32).wrapping_mul(0x8da6_b343)
        ^ (y as u32).wrapping_mul(0xd816_3841)
        ^ (z as u32).wrapping_mul(0xcb1a_b31f);
    bits ^= bits >> 16;
    bits = bits.wrapping_mul(0x85eb_ca6b);
    (bits >> 8) as f32 / 16_777_216.0
}

fn coarse_start(
    world: &CollisionWorld,
    request: SearchRequest,
    start: Start,
    variants: &[Variant],
    candidates: &mut Vec<Candidate>,
) {
    let mut local = Vec::with_capacity(8);
    let strengths = request
        .strength
        .as_ref()
        .map_or(ThrowStrength::ALL.as_slice(), std::slice::from_ref);
    for &variant in variants {
        let launch = if variant.style.is_crouched() {
            start.crouching
        } else {
            start.standing
        };
        let Some(launch) = launch else { continue };
        let offset = request.target - launch;
        let distance = offset.truncate().length();
        let yaw = offset.y.atan2(offset.x).to_degrees();
        let distance = (distance - variant.motion.forward_distance()).max(0.0);
        let directions: &[_] = if distance < 300.0 {
            &[0.0, -21.0, 21.0, -55.0, 55.0, -105.0, 105.0, 180.0]
        } else {
            &[0.0, -14.0, 14.0, -38.0, 38.0, -75.0, 75.0]
        };
        let mut releases = [None; 8];
        for &strength in strengths {
            let delta = offset.z - variant.motion.release_height(strength);
            let angles = coarse_angles(request.grenade, variant.motion, strength, distance, delta);
            for (&turn, cached_release) in directions.iter().zip(&mut releases) {
                let yaw = normalized_yaw(yaw + turn);
                let Some(release) = *cached_release.get_or_insert_with(|| {
                    world.player_release(launch, variant.style, variant.timing, yaw)
                }) else {
                    continue;
                };
                let pitches = if turn == 0.0 {
                    angles.as_slice()
                } else {
                    angles.direction_subset()
                };
                for &pitch in pitches {
                    let throw = Throw {
                        grenade: request.grenade,
                        style: variant.style,
                        strength,
                        timing: variant.timing,
                        pitch,
                        yaw,
                    };
                    if let Some(outcome) = world.simulate(release, throw, |_| {}) {
                        let distance_squared = outcome.endpoint.distance_squared(request.target);
                        save_local(
                            &mut local,
                            Candidate {
                                start: launch,
                                throw,
                                outcome,
                                distance_squared,
                            },
                        );
                    }
                }
            }
        }
    }
    candidates.extend(local);
}

fn save_local(candidates: &mut Vec<Candidate>, candidate: Candidate) {
    if !candidate.distance_squared.is_finite() {
        return;
    }
    if let Some(similar) = candidates
        .iter_mut()
        .find(|existing| candidate.similar(**existing, 1.0, 8.0))
    {
        if Candidate::compare(&candidate, similar).is_lt() {
            *similar = candidate;
        }
    } else if candidates.len() < 8 {
        candidates.push(candidate);
    } else if let Some(worst) = candidates
        .iter_mut()
        .max_by(|a, b| Candidate::compare(a, b))
        && Candidate::compare(&candidate, worst).is_lt()
    {
        *worst = candidate;
    }
}

#[derive(Debug)]
struct PitchSeeds {
    angles: [f32; 10],
    count: usize,
    core: usize,
}

impl PitchSeeds {
    fn push(&mut self, pitch: f32) {
        let pitch = pitch.clamp(-89.0, 89.0);
        if self.count < self.angles.len()
            && self
                .as_slice()
                .iter()
                .all(|existing| (existing - pitch).abs() > 1.5)
        {
            self.angles[self.count] = pitch;
            self.count += 1;
        }
    }

    fn as_slice(&self) -> &[f32] {
        &self.angles[..self.count]
    }

    fn direction_subset(&self) -> &[f32] {
        &self.angles[..self.core]
    }
}

fn coarse_angles(
    grenade: Grenade,
    motion: PlayerMotion,
    strength: ThrowStrength,
    distance: f32,
    height: f32,
) -> PitchSeeds {
    let mut pitches = PitchSeeds {
        angles: [0.0; 10],
        count: 0,
        core: 0,
    };
    let speed = strength.speed();
    let horizontal = motion.inherited_forward;
    let vertical = motion.inherited_up;
    let limit = grenade.air_time_limit().min(8.0);
    let free_velocity = |time: f32| {
        let effective_time = time + 16.0 / speed;
        let vx = (distance - horizontal * time) / effective_time;
        let vz = (height - vertical * time + 0.5 * GRENADE_GRAVITY * time * time) / effective_time;
        (vx, vz)
    };
    let speed_error = |time| {
        let (vx, vz) = free_velocity(time);
        vx * vx + vz * vz - speed * speed
    };
    let pitch_for_time = |time| {
        let (vx, vz) = free_velocity(time);
        source_pitch(-vz.atan2(vx.max(0.0)).to_degrees())
    };

    if matches!(grenade, Grenade::He | Grenade::Flash) {
        pitches.push(pitch_for_time(limit));
    }
    let mut previous = 0.02;
    let mut previous_error = speed_error(previous);
    let mut closest = previous;
    let mut closest_error = previous_error.abs();
    for sample in 1..=16 {
        let time = limit * sample as f32 / 16.0;
        let error = speed_error(time);
        if error.abs() < closest_error {
            closest = time;
            closest_error = error.abs();
        }
        if error.signum() != previous_error.signum() {
            let mut low = previous;
            let mut high = time;
            for _ in 0..9 {
                let middle = (low + high) * 0.5;
                if speed_error(middle).signum() == previous_error.signum() {
                    low = middle;
                } else {
                    high = middle;
                }
            }
            pitches.push(pitch_for_time((low + high) * 0.5));
        }
        previous = time;
        previous_error = error;
    }
    if pitches.count < 2 {
        pitches.push(pitch_for_time(closest));
    }
    // Low and high banks remain represented when the unobstructed endpoint has no solution.
    pitches.push(0.0);
    pitches.push(-47.0);
    pitches.core = pitches.count;
    let aim = pitches.angles[0];
    pitches.push(aim - 11.0);
    pitches.push(aim + 13.0);
    pitches.push(33.0);
    pitches.push(-70.0);
    pitches
}

fn source_pitch(release_pitch: f32) -> f32 {
    let inverse_scale = if release_pitch < -10.0 {
        9.0 / 8.0
    } else {
        9.0 / 10.0
    };
    (release_pitch + 10.0) * inverse_scale
}

fn refine(
    world: &CollisionWorld,
    request: SearchRequest,
    seed: Candidate,
    state: &JobState,
) -> Result<Candidate, SearchError> {
    let mut best = seed;
    let move_start = request.exact_start.is_none();
    let directions = [(1.0, 0.0), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0)];
    for (angle_step, ground_step) in [
        (9.0, 22.0),
        (4.5, 11.0),
        (2.0, 5.0),
        (0.8, 2.0),
        (0.3, 0.8),
        (0.1, 0.3),
    ] {
        state.check()?;
        for _ in 0..2 {
            let anchor = best;
            for (dx, dy) in
                directions
                    .into_iter()
                    .chain([(1.0, 1.0), (-1.0, 1.0), (1.0, -1.0), (-1.0, -1.0)])
            {
                let throw = Throw {
                    pitch: (anchor.throw.pitch + dx * angle_step).clamp(-89.0, 89.0),
                    yaw: normalized_yaw(anchor.throw.yaw + dy * angle_step),
                    ..anchor.throw
                };
                improve(world, request.target, anchor.start, throw, &mut best);
            }
            for (dx, dy) in
                directions
                    .into_iter()
                    .take(if move_start { directions.len() } else { 0 })
            {
                let above = anchor.start + Vec3::new(dx * ground_step, dy * ground_step, 17.0);
                let Some(ground) = world.ground_below(above, 34.0) else {
                    continue;
                };
                let Some(start) = world.settle_feet(ground, anchor.throw.style) else {
                    continue;
                };
                if request.zone.contains(start) {
                    improve(world, request.target, start, anchor.throw, &mut best);
                }
            }
            if best.distance_squared >= anchor.distance_squared {
                break;
            }
        }
    }
    Ok(best)
}

fn improve(world: &CollisionWorld, target: Vec3, start: Vec3, throw: Throw, best: &mut Candidate) {
    if let Some(trial) = Candidate::evaluate(world, target, start, throw)
        && Candidate::compare(&trial, best).is_lt()
    {
        *best = trial;
    }
}
