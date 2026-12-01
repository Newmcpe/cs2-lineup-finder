use anyhow::{Context, Result, ensure};
use bevy::math::Vec3;

pub(super) fn triangles(bytes: &[u8]) -> Result<Vec<[Vec3; 3]>> {
    let mut input = Input { bytes, offset: 0 };
    ensure!(
        input.u32()? == 0xfeed_face,
        "missing Source 2 NAV signature"
    );
    let version = input.u32()?;
    ensure!(
        (31..=36).contains(&version),
        "unsupported Source 2 NAV version {version}"
    );
    input.skip(5)?; // Subversion and analyzed flag.
    for _ in 0..u16::from_le_bytes(input.bytes()?) {
        let length = u16::from_le_bytes(input.bytes()?) as usize;
        input.skip(length)?;
    }
    input.skip(1)?; // Unnamed areas flag.
    if version >= 36 {
        input.skip_nav_settings()?;
    }

    let corner_count = input.count(12)?;
    let corners: Vec<_> = (0..corner_count)
        .map(|_| input.vector())
        .collect::<Result<_>>()?;
    let polygon_count = input.count(1)?;
    let mut polygons = Vec::with_capacity(polygon_count);
    for _ in 0..polygon_count {
        let count = input.u8()? as usize;
        let mut points = Vec::with_capacity(count);
        for _ in 0..count {
            let corner = input.u32()? as usize;
            points.push(
                *corners
                    .get(corner)
                    .context("NAV polygon references missing corner")?,
            );
        }
        let stationary = version < 35 || input.u32()? == u32::MAX;
        polygons.push((stationary, points));
    }

    if version >= 32 && input.u32()? & 1 != 0 {
        input.skip_items(12)?; // Per-corner gravity coordinates.
    }
    if version >= 35 {
        for _ in 0..input.count(49)? {
            input.skip_cstr()?;
            input.skip(48)?; // Movable mesh transform.
        }
    }
    if version >= 36 {
        input.skip_nav_settings()?;
    }

    let mut walkable = Vec::new();
    for _ in 0..input.count(21)? {
        input.skip(12)?; // Area ID and attribute flags.
        let hull = input.u8()?;
        let polygon = input.u32()? as usize;
        let (stationary, points) = polygons
            .get(polygon)
            .context("NAV area references missing polygon")?;
        input.skip(4)?;
        for _ in points {
            input.skip_items(8)?; // Edge connections.
        }
        let hiding_spots = input.u8()? as usize;
        input.skip(hiding_spots * 17)?;
        ensure!(
            input.u32()? == 0,
            "unsupported legacy encounter paths in NAV"
        );
        input.skip_items(4)?; // Ladders above.
        input.skip_items(4)?; // Ladders below.

        if hull == 0
            && *stationary
            && let Some((&first, rest)) = points.split_first()
        {
            for pair in rest.windows(2) {
                let [b, c] = [pair[0], pair[1]];
                let signed_area = (b - first).cross(c - first).z;
                if signed_area.abs() > 1e-5 {
                    walkable.push(if signed_area > 0.0 {
                        [first, b, c]
                    } else {
                        [first, c, b]
                    });
                }
            }
        }
    }
    ensure!(
        !walkable.is_empty(),
        "NAV has no stationary player polygons"
    );
    Ok(walkable)
}

struct Input<'a> {
    bytes: &'a [u8],
    offset: usize,
}

impl Input<'_> {
    fn take(&mut self, length: usize) -> Result<&[u8]> {
        let end = self
            .offset
            .checked_add(length)
            .context("NAV offset overflow")?;
        let value = self
            .bytes
            .get(self.offset..end)
            .context("truncated NAV block")?;
        self.offset = end;
        Ok(value)
    }

    fn bytes<const N: usize>(&mut self) -> Result<[u8; N]> {
        Ok(self.take(N)?.try_into()?)
    }

    fn skip(&mut self, length: usize) -> Result<()> {
        self.take(length)?;
        Ok(())
    }

    fn u8(&mut self) -> Result<u8> {
        Ok(u8::from_le_bytes(self.bytes()?))
    }

    fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.bytes()?))
    }

    fn vector(&mut self) -> Result<Vec3> {
        let position = Vec3::new(
            f32::from_le_bytes(self.bytes()?),
            f32::from_le_bytes(self.bytes()?),
            f32::from_le_bytes(self.bytes()?),
        );
        ensure!(position.is_finite(), "invalid NAV position");
        Ok(position)
    }

    fn count(&mut self, size: usize) -> Result<usize> {
        let count = self.u32()? as usize;
        ensure!(
            count <= (self.bytes.len() - self.offset) / size,
            "invalid NAV item count"
        );
        Ok(count)
    }

    fn skip_items(&mut self, size: usize) -> Result<()> {
        let count = self.count(size)?;
        self.skip(count * size)
    }

    fn skip_cstr(&mut self) -> Result<()> {
        let length = self.bytes[self.offset..]
            .iter()
            .position(|&byte| byte == 0)
            .context("unterminated NAV string")?
            + 1;
        self.skip(length)
    }

    fn skip_nav_settings(&mut self) -> Result<()> {
        self.skip(self.offset.next_multiple_of(8) - self.offset)?;
        ensure!(
            self.u32()? == 0x4b56_3305,
            "unsupported NAV settings KV3 version"
        );
        self.skip(16)?; // Format GUID.
        let method = self.u32()?;
        self.skip(24)?;
        let uncompressed = self.u32()? as usize;
        let compressed = self.u32()? as usize;
        ensure!(
            self.u32()? == 0,
            "unsupported external blobs in NAV settings"
        );
        self.skip(60)?; // Remaining KV3 v5 header.
        self.skip(match method {
            0 => uncompressed,
            1 | 2 => compressed,
            _ => anyhow::bail!("unsupported NAV settings KV3 compression {method}"),
        })
    }
}
