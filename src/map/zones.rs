use std::fmt;

use bevy::math::{Vec2, Vec3};

/// Named launch regions in Mirage, based on the installed map's `env_cs_place`
/// brushes and manually marked Pit and Tetris callouts. Navigation and collision
/// checks inside these volumes determine which positions can launch a lineup.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum StartZone {
    TSpawn,
    CtSpawn,
    Pit,
    Ramp,
    Tetris,
    ASite,
    Palace,
    Scaffolding,
    PalaceAlley,
    Stairs,
    Jungle,
    Connector,
    Mid,
    TopMid,
    Window,
    Catwalk,
    Underpass,
    Ladder,
    BSite,
    Apartments,
    Market,
    Van,
    House,
    BackAlley,
    SideAlley,
}

#[derive(Debug)]
struct Zone {
    name: &'static str,
    height: [f32; 2],
    center: Vec3,
    outline: &'static [[f32; 2]],
}

impl Zone {
    const fn new(
        name: &'static str,
        height: [f32; 2],
        center: Vec3,
        outline: &'static [[f32; 2]],
    ) -> Self {
        Self {
            name,
            height,
            center,
            outline,
        }
    }
}

impl StartZone {
    pub(crate) const ALL: [Self; 25] = [
        Self::TSpawn,
        Self::CtSpawn,
        Self::Pit,
        Self::Ramp,
        Self::Tetris,
        Self::ASite,
        Self::Palace,
        Self::Scaffolding,
        Self::PalaceAlley,
        Self::Stairs,
        Self::Jungle,
        Self::Connector,
        Self::Mid,
        Self::TopMid,
        Self::Window,
        Self::Catwalk,
        Self::Underpass,
        Self::Ladder,
        Self::BSite,
        Self::Apartments,
        Self::Market,
        Self::Van,
        Self::House,
        Self::BackAlley,
        Self::SideAlley,
    ];

    pub(crate) fn center(self) -> Vec3 {
        self.definition().center
    }

    /// Counterclockwise outline in native CS2 (X, Y) coordinates.
    pub(crate) fn outline(self) -> &'static [[f32; 2]] {
        self.definition().outline
    }

    pub(crate) fn bounds(self) -> (Vec3, Vec3) {
        let [bottom, top] = self.definition().height;
        let mut min = Vec2::splat(f32::INFINITY);
        let mut max = Vec2::splat(f32::NEG_INFINITY);
        for &vertex in self.outline() {
            let vertex = Vec2::from_array(vertex);
            min = min.min(vertex);
            max = max.max(vertex);
        }
        (min.extend(bottom), max.extend(top))
    }

    pub(crate) fn contains(self, point: Vec3) -> bool {
        let [bottom, top] = self.definition().height;
        if !point.is_finite() || !(bottom..=top).contains(&point.z) {
            return false;
        }
        let xy = point.truncate();
        let outline = self.outline();
        outline
            .iter()
            .zip(outline.iter().cycle().skip(1))
            .all(|(&from, &to)| {
                let from = Vec2::from_array(from);
                let to = Vec2::from_array(to);
                (to - from).perp_dot(xy - from) >= -0.01
            })
    }

    fn definition(self) -> Zone {
        match self {
            Self::TSpawn => Zone::new(
                "T Spawn",
                [-267.0, -56.0],
                Vec3::new(1217.0, -159.5, -164.0),
                &[
                    [1096.0, -688.0],
                    [1264.0, -1248.0],
                    [1408.0, -1248.0],
                    [1408.0, 525.0],
                    [1096.0, 525.0],
                ],
            ),
            Self::CtSpawn => Zone::new(
                "CT Spawn",
                [-322.0, -40.0],
                Vec3::new(-1760.0, -1920.0, -266.3),
                &[
                    [-2032.0, -2048.0],
                    [-1736.0, -2464.0],
                    [-1056.0, -2464.0],
                    [-1056.0, -2200.0],
                    [-1368.0, -825.0],
                    [-1450.0, -750.0],
                    [-1736.0, -750.0],
                    [-2032.0, -1736.0],
                ],
            ),
            Self::Pit => Zone::new(
                "Pit / Lower A Ramp",
                [-266.0, -56.0],
                Vec3::new(463.0, -1584.5, -243.5),
                &[
                    [352.0, -1728.0],
                    [536.0, -1728.0],
                    [536.0, -1424.0],
                    [352.0, -1424.0],
                ],
            ),
            Self::Ramp => Zone::new(
                "A Ramp",
                [-266.0, -56.0],
                Vec3::new(292.0, -1591.0, -176.0),
                &[
                    [208.0, -1728.0],
                    [536.0, -1728.0],
                    [536.0, -1424.0],
                    [208.0, -1424.0],
                ],
            ),
            Self::Tetris => Zone::new(
                "Tetris",
                [-181.0, -68.0],
                Vec3::new(-53.0, -1434.0, -120.0),
                &[
                    [-192.0, -1500.0],
                    [160.0, -1500.0],
                    [176.0, -1430.0],
                    [160.0, -1320.0],
                    [-158.0, -1320.0],
                    [-192.0, -1370.0],
                ],
            ),
            Self::ASite => Zone::new(
                "A Site",
                [-202.0, -48.0],
                Vec3::new(-443.5, -2114.0, -180.0),
                &[
                    [-775.0, -2528.0],
                    [176.0, -2528.0],
                    [176.0, -1424.0],
                    [-544.0, -1320.0],
                    [-775.0, -1320.0],
                ],
            ),
            Self::Palace => Zone::new(
                "Palace",
                [-170.0, 64.0],
                Vec3::new(833.5, -2112.5, -22.5),
                &[
                    [24.0, -2376.0],
                    [1048.0, -2376.0],
                    [1375.0, -1472.0],
                    [1375.0, -1288.0],
                    [1275.0, -1288.0],
                    [896.0, -1378.0],
                    [24.0, -2202.0],
                ],
            ),
            Self::Scaffolding => Zone::new(
                "A Balcony",
                [-42.0, 71.0],
                Vec3::new(55.0, -2021.0, -40.0),
                &[
                    [-48.0, -2200.0],
                    [152.0, -2200.0],
                    [152.0, -1856.0],
                    [-48.0, -1856.0],
                ],
            ),
            Self::PalaceAlley => Zone::new(
                "Palace Alley",
                [-274.0, 8.0],
                Vec3::new(1025.0, -1085.0, -263.5),
                &[
                    [568.0, -1720.0],
                    [832.0, -1720.0],
                    [1250.0, -1264.0],
                    [1250.0, -700.0],
                    [1104.0, -700.0],
                    [568.0, -1024.0],
                ],
            ),
            Self::Stairs => Zone::new(
                "A Stairs",
                [-170.0, 67.0],
                Vec3::new(-511.0, -1441.0, -88.8),
                &[
                    [-525.0, -1625.0],
                    [-400.0, -1625.0],
                    [-400.0, -1304.0],
                    [-525.0, -1304.0],
                ],
            ),
            Self::Jungle => Zone::new(
                "Jungle",
                [-170.0, -61.0],
                Vec3::new(-997.0, -1382.0, -167.0),
                &[
                    [-1272.0, -1550.0],
                    [-808.0, -1550.0],
                    [-808.0, -1304.0],
                    [-1152.0, -1240.0],
                    [-1272.0, -1240.0],
                ],
            ),
            Self::Connector => Zone::new(
                "Connector",
                [-266.0, -61.0],
                Vec3::new(-655.5, -1114.0, -175.0),
                &[
                    [-800.0, -1280.0],
                    [-544.0, -1280.0],
                    [-544.0, -824.0],
                    [-800.0, -824.0],
                ],
            ),
            Self::Mid => Zone::new(
                "Mid",
                [-282.0, -16.0],
                Vec3::new(-416.0, -713.5, -270.4),
                &[
                    [-1056.0, -800.0],
                    [-375.0, -950.0],
                    [50.0, -950.0],
                    [50.0, -520.0],
                    [-1056.0, -520.0],
                ],
            ),
            Self::TopMid => Zone::new(
                "Top Mid",
                [-226.0, -48.0],
                Vec3::new(376.5, -633.5, -164.1),
                &[[24.0, -950.0], [500.0, -950.0], [500.0, 16.0], [24.0, 16.0]],
            ),
            Self::Window => Zone::new(
                "Mid Window",
                [-170.0, -61.0],
                Vec3::new(-1187.0, -754.0, -168.0),
                &[
                    [-1325.0, -1175.0],
                    [-1128.0, -1175.0],
                    [-1128.0, -456.0],
                    [-1325.0, -456.0],
                ],
            ),
            Self::Catwalk => Zone::new(
                "Catwalk / B Short",
                [-186.0, -24.0],
                Vec3::new(-509.5, -478.0, -165.5),
                &[
                    [-1144.0, 88.0],
                    [-912.0, -500.0],
                    [25.0, -500.0],
                    [25.0, -328.0],
                    [-728.0, 288.0],
                    [-1144.0, 288.0],
                ],
            ),
            Self::Underpass => Zone::new(
                "Underpass",
                [-370.0, -205.0],
                Vec3::new(-953.5, -220.0, -364.0),
                &[
                    [-1056.0, -488.0],
                    [-960.0, -488.0],
                    [-375.0, 350.0],
                    [-375.0, 475.0],
                    [-1056.0, 475.0],
                ],
            ),
            Self::Ladder => Zone::new(
                "Ladder Room",
                [-170.0, 64.0],
                Vec3::new(-1084.5, -197.5, -60.0),
                &[
                    [-1208.0, -400.0],
                    [-1128.0, -400.0],
                    [-975.0, -224.0],
                    [-975.0, -50.0],
                    [-1208.0, -50.0],
                ],
            ),
            Self::BSite => Zone::new(
                "B Site",
                [-178.0, 0.0],
                Vec3::new(-2088.0, 197.0, -160.0),
                &[
                    [-2650.0, -256.0],
                    [-1568.0, -256.0],
                    [-1280.0, 120.0],
                    [-1280.0, 624.0],
                    [-2650.0, 624.0],
                ],
            ),
            Self::Apartments => Zone::new(
                "B Apartments",
                [-90.0, 59.0],
                Vec3::new(-1738.0, 690.0, -48.0),
                &[
                    [-2075.0, 675.0],
                    [-1208.0, 408.0],
                    [-1024.0, 408.0],
                    [-1024.0, 850.0],
                    [-2075.0, 850.0],
                ],
            ),
            Self::Market => Zone::new(
                "Market",
                [-170.0, -48.0],
                Vec3::new(-2083.0, -521.0, -168.0),
                &[
                    [-2375.0, -704.0],
                    [-1552.0, -704.0],
                    [-1552.0, -496.0],
                    [-1880.0, -300.0],
                    [-2375.0, -300.0],
                ],
            ),
            Self::Van => Zone::new(
                "B Van",
                [-178.0, 66.0],
                Vec3::new(-2284.5, 767.5, -126.6),
                &[
                    [-2400.0, 632.0],
                    [-2112.0, 632.0],
                    [-2112.0, 824.0],
                    [-2400.0, 824.0],
                ],
            ),
            Self::House => Zone::new(
                "House / TV Room",
                [-138.0, 0.0],
                Vec3::new(355.0, 785.5, -136.0),
                &[
                    [-100.0, 750.0],
                    [496.0, 584.0],
                    [720.0, 584.0],
                    [720.0, 688.0],
                    [656.0, 896.0],
                    [-100.0, 896.0],
                ],
            ),
            Self::BackAlley => Zone::new(
                "Back Alley",
                [-138.0, 33.0],
                Vec3::new(-460.0, 697.0, -72.0),
                &[
                    [-944.0, 520.0],
                    [-336.0, 350.0],
                    [-128.0, 350.0],
                    [-128.0, 896.0],
                    [-472.0, 896.0],
                    [-944.0, 624.0],
                ],
            ),
            Self::SideAlley => Zone::new(
                "Side Alley",
                [-266.0, -87.0],
                Vec3::new(690.0, 436.0, -255.0),
                &[
                    [152.0, 8.0],
                    [408.0, 8.0],
                    [1080.0, 425.0],
                    [1080.0, 656.0],
                    [152.0, 656.0],
                ],
            ),
        }
    }
}

impl fmt::Display for StartZone {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.definition().name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_zone_camera_anchor_is_inside_its_footprint_and_height() {
        for zone in StartZone::ALL {
            assert!(zone.contains(zone.center()), "{zone}");
        }
    }

    #[test]
    fn zone_search_respects_diagonal_edges_and_stacked_floors() {
        assert!(!StartZone::TSpawn.contains(Vec3::new(1100.0, -1200.0, -160.0)));
        assert!(StartZone::Underpass.contains(Vec3::new(-950.0, -220.0, -364.0)));
        assert!(!StartZone::Underpass.contains(Vec3::new(-950.0, -220.0, -160.0)));
    }
}
