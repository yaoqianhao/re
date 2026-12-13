//! 相机：透视（缺省）与正交两种投影。

use glam::{Mat4, Vec3};

/// 投影方式。
///
/// **缺省 [`Projection::Perspective`] 是刻意的**：既有的每个 `Camera` 字面量不写这个字段，
/// 就还是原来的透视投影，像素零迁移由构造保证，而不是靠「记得别改」。
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Projection {
    /// 透视：`fov_deg` 垂直视场角 + `aspect` 宽高比。
    #[default]
    Perspective,
    /// 正交：半宽 `xmag` / 半高 `ymag`，**世界单位、与距离无关**。
    ///
    /// 这两个量直接决定视锥的左右/上下，所以 `aspect` 与 `fov_deg` 都不参与投影 ——
    /// glTF 的 `orthographic` 也是这么定义的（`xmag`/`ymag` 独立于视口比例）。
    Orthographic { xmag: f32, ymag: f32 },
}

impl Projection {
    /// 正交投影，非正 / NaN 的半宽半高按 1e-4 兜底（否则投影矩阵退化，整屏一个像素）。
    pub fn orthographic(xmag: f32, ymag: f32) -> Self {
        let x = if xmag.is_finite() { xmag.abs() } else { 0.0 };
        let y = if ymag.is_finite() { ymag.abs() } else { 0.0 };
        Self::Orthographic {
            xmag: x.max(1e-4),
            ymag: y.max(1e-4),
        }
    }

    pub fn is_orthographic(&self) -> bool {
        matches!(self, Self::Orthographic { .. })
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Camera {
    pub position: Vec3,
    pub target: Vec3,
    pub up: Vec3,
    /// 垂直视场角（角度制）。正交投影下不参与投影（保留是为了 HUD / 拾取退化时的参考）。
    pub fov_deg: f32,
    pub znear: f32,
    pub zfar: f32,
    pub aspect: f32,
    /// 投影方式，缺省透视。
    pub projection: Projection,
}

impl Default for Camera {
    fn default() -> Self {
        Self {
            position: Vec3::new(4.0, 3.0, 6.0),
            target: Vec3::ZERO,
            up: Vec3::Y,
            fov_deg: 60.0,
            znear: 0.05,
            zfar: 500.0,
            aspect: 16.0 / 9.0,
            projection: Projection::Perspective,
        }
    }
}

impl Camera {
    pub fn new(position: Vec3, target: Vec3) -> Self {
        Self {
            position,
            target,
            ..Default::default()
        }
    }

    pub fn view(&self) -> Mat4 {
        glam::camera::rh::view::look_at_mat4(self.position, self.target, self.up)
    }

    /// 注意：使用 directx 风格投影（NDC 深度 0..1、Y 向上），与 wgpu 一致。
    pub fn projection(&self) -> Mat4 {
        // wgpu 的 NDC 深度区间是 [0, 1]，对应 glam 的 directx 投影族
        match self.projection {
            Projection::Perspective => glam::camera::rh::proj::directx::perspective(
                self.fov_deg.to_radians(),
                self.aspect.max(1e-4),
                self.znear,
                self.zfar,
            ),
            Projection::Orthographic { xmag, ymag } => {
                // glam 在 `glam-assert` 下对 `left == right` / `near == far` 会 panic，
                // 这里先把两个退化口径兜住（资产里 `znear = 0` 并不罕见）。
                let near = self.znear.max(1e-6);
                let far = self.zfar.max(near + 1e-6);
                let (xm, ym) = (xmag.max(1e-6), ymag.max(1e-6));
                glam::camera::rh::proj::directx::orthographic(-xm, xm, -ym, ym, near, far)
            }
        }
    }

    pub fn view_projection(&self) -> Mat4 {
        self.projection() * self.view()
    }

    /// 可见子视锥的 8 个世界角点（先近平面 4 个、再远平面 4 个）。
    ///
    /// 顺序：近平面 (-x,-y) (+x,-y) (+x,+y) (-x,+y)，远平面同序。近 / 远参数会被
    /// 夹到合法区间（`near > 0`、`far >= near`），喂什么都退化不出 NaN。
    ///
    /// 透视是**梯形**（半宽 `tan(yfov/2)·aspect·d`），正交是**矩形**（恒为 `xmag` /
    /// `ymag`）。方向光阴影的级联拟合吃这组角点，所以两者必须分开算 —— 把正交
    /// 当透视套会让远平面的取景凭空张开。
    pub fn frustum_corners(&self, near: f32, far: f32) -> [Vec3; 8] {
        let near = if near.is_finite() && near > 1e-4 {
            near
        } else {
            1e-3
        };
        let far = if far.is_finite() && far > near {
            far
        } else {
            near + 1.0
        };
        // 相机基：与 `view()` 同一套 look_at 约定（-z 为前）
        let inv = self.view().inverse();
        let right = inv.x_axis.truncate().normalize_or_zero();
        let up = inv.y_axis.truncate().normalize_or_zero();
        let forward = -inv.z_axis.truncate().normalize_or_zero();
        let right = if right.length_squared() > 0.5 {
            right
        } else {
            Vec3::X
        };
        let up = if up.length_squared() > 0.5 {
            up
        } else {
            Vec3::Y
        };
        let forward = if forward.length_squared() > 0.5 {
            forward
        } else {
            Vec3::NEG_Z
        };
        let tan_half_v = (self.fov_deg.clamp(1.0, 179.0) * 0.5).to_radians().tan();
        let tan_half_h = tan_half_v * self.aspect.max(1e-4);
        let mut out = [Vec3::ZERO; 8];
        for (i, d) in [near, far].into_iter().enumerate() {
            let center = self.position + forward * d;
            // 透视分支保持原式不动 —— 这条路径决定全部阴影贴图的取景，改一点就换像素
            let (hx, hy) = match self.projection {
                Projection::Perspective => (right * (tan_half_h * d), up * (tan_half_v * d)),
                Projection::Orthographic { xmag, ymag } => (right * xmag, up * ymag),
            };
            out[i * 4] = center - hx - hy;
            out[i * 4 + 1] = center + hx - hy;
            out[i * 4 + 2] = center + hx + hy;
            out[i * 4 + 3] = center - hx + hy;
        }
        out
    }

    /// 屏幕像素 → 世界射线（扩展三十四）。`x`/`y` 为窗口坐标：左上原点、y 向下。
    ///
    /// `width`/`height` 传窗口逻辑像素尺寸；非正数按 1 兜底，避免除零。
    /// 相机 `aspect` 与这里的宽高比不一致时以 `aspect` 为准（投影矩阵里已经用了它），
    /// 调用方应保证两者同源，否则拾取会与画面有偏移。
    pub fn screen_ray(&self, x: f32, y: f32, width: f32, height: f32) -> crate::pick::Ray {
        let w = if width > 0.0 { width } else { 1.0 };
        let h = if height > 0.0 { height } else { 1.0 };
        // 像素 → NDC：x 向右为 +1，屏幕 y 向下而 NDC y 向上，因此要取反
        self.ndc_ray((x / w) * 2.0 - 1.0, 1.0 - (y / h) * 2.0)
    }

    /// NDC → 世界射线。NDC 深度 0 为近平面、1 为远平面（与 [`Camera::projection`] 一致）。
    ///
    /// 做法是反投影近/远两点再连线：这样透视除法、非对称视锥（将来若加）都由矩阵自己处理，
    /// 不必在相机这层重写一遍投影公式。反投影退化（矩阵不可逆 / 齐次 w 为 0）时
    /// 退回「从相机位置沿视线前向」这条保守射线。
    pub fn ndc_ray(&self, nx: f32, ny: f32) -> crate::pick::Ray {
        let inverse = self.view_projection().inverse();
        let near = inverse * glam::Vec4::new(nx, ny, 0.0, 1.0);
        let far = inverse * glam::Vec4::new(nx, ny, 1.0, 1.0);
        let forward = (self.target - self.position).normalize_or_zero();
        let forward = if forward.length_squared() > 0.5 {
            forward
        } else {
            Vec3::NEG_Z
        };
        if near.w.abs() < 1e-9 || far.w.abs() < 1e-9 {
            return crate::pick::Ray::new(self.position, forward);
        }
        let near_pos = near.truncate() / near.w;
        let far_pos = far.truncate() / far.w;
        let dir = far_pos - near_pos;
        if !dir.is_finite() || dir.length_squared() < 1e-12 {
            return crate::pick::Ray::new(self.position, forward);
        }
        // 透视：起点用相机位置而不是近平面点 —— 两者在同一条射线上，但相机位置不受
        // znear 影响，「贴脸的物件」也能被点中。
        //
        // 正交：**必须**用近平面点。正交下所有像素的射线方向相同，区别全在原点；
        // 用相机位置当起点会让每个像素都从同一点出发、沿平行方向走，等于把
        // 「屏幕上的位置」整个丢掉 —— 拾取会全屏命中同一批物件。
        let origin = match self.projection {
            Projection::Perspective => self.position,
            Projection::Orthographic { .. } => near_pos,
        };
        crate::pick::Ray::new(origin, dir)
    }

    pub fn orbit(&mut self, yaw_deg: f32, pitch_deg: f32) {
        let offset = self.position - self.target;
        let radius = offset.length().max(1e-3);
        let mut yaw = offset.z.atan2(offset.x);
        let mut pitch = (offset.y / radius).asin();
        yaw += yaw_deg.to_radians();
        pitch = (pitch + pitch_deg.to_radians()).clamp(-1.5, 1.5);
        self.position = self.target
            + Vec3::new(
                radius * pitch.cos() * yaw.cos(),
                radius * pitch.sin(),
                radius * pitch.cos() * yaw.sin(),
            );
    }
}

/// 资产自带的相机（`cameras` 核心规范，B6）。
///
/// 与 [`Camera`] 的区别是「一份可选用的取景清单」与「当前正在用的那台」：资产里可以
/// 有好几台相机（`Cameras` 样例有透视 + 正交各一台），只有显式
/// `Scene::apply_asset_camera` 才会接管渲染。
///
/// **不自动接管**是刻意的：glTF 的相机节点没有几何、也不参与着色，自动套用会凭空改掉
/// 所有带相机资产的构图（样本里 16 个模型 / 32 个变体）。
#[derive(Debug, Clone, PartialEq)]
pub struct SceneCamera {
    /// 场景内唯一名：`<资产 stem>/<相机名>`。
    pub name: String,
    pub asset: crate::AssetId,
    /// 世界坐标（已按资产实例的摆放变换过）。
    pub position: Vec3,
    /// 视线落点（位置 + 朝向 × 1m）：与 `Camera::target` 同口径。
    pub target: Vec3,
    pub up: Vec3,
    pub fov_deg: f32,
    pub znear: f32,
    pub zfar: f32,
    /// `Some` = 相机自己声明了宽高比（glTF `aspectRatio`）；`None` = 跟随视口。
    pub aspect: Option<f32>,
    /// `Some((xmag, ymag))` = 正交相机（glTF `orthographic`）。接管时原样落到
    /// [`Projection::Orthographic`]；`None` = 透视。
    pub orthographic: Option<(f32, f32)>,
}
