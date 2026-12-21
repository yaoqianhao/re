//! 单张贴图的 UV 仿射变换（glTF `KHR_texture_transform`）。
//!
//! 与场景材质的「材质级 uv 变换」(`scene_material::UvSettings`) 是两回事：
//! 后者对整个材质所有贴图统一施加、以 (0.5, 0.5) 为中心旋转（美术友好）；
//! 这里按 glTF 规范**逐贴图槽位**施加、绕 UV 原点旋转，用于图集 / 平铺差异。
//!
//! 语义（glTF 2.0 KHR_texture_transform）：
//!
//! ```text
//! uv' = offset + R(-rotation) * (scale * uv)
//! ```
//!
//! 即规范那张行向量矩阵
//!
//! ```text
//! | sx·cos(r)   sx·sin(r)   0 |
//! | -sy·sin(r)  sy·cos(r)   0 |
//! | offset.x    offset.y    1 |
//! ```
//!
//! 的列向量等价形式。负号不是笔误：UV 的 v 轴朝下，规范说的「逆时针」
//! 指图像视觉空间的逆时针，在 (u,v) 坐标里就是 `-rotation`。官方
//! glTF-Sample-Viewer（`gltf/material.js::updateTextureTransforms`）用的
//! 也是这一组符号。
//!
//! `rotation` 是弧度、视觉空间逆时针；`scale` 与 `offset` 都作用在归一化 UV 上。
//! 三个字段都缺省时是恒等变换 —— 这是零迁移的锚点：所有旧资产
//! `slot_uv` 全为恒等，着色器走直通分支，采样坐标与改造前逐位相同。

/// 单张贴图的 UV 仿射变换。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct UvTransform {
    /// 平移（归一化 UV 单位）。
    pub offset: [f32; 2],
    /// 缩放（缺省 1,1）。
    pub scale: [f32; 2],
    /// 旋转（弧度，逆时针，绕 UV 原点）。
    pub rotation: f32,
}

impl UvTransform {
    /// 恒等变换。
    pub const IDENTITY: Self = Self {
        offset: [0.0, 0.0],
        scale: [1.0, 1.0],
        rotation: 0.0,
    };

    /// 是否恒等。着色器用同一个判据走直通分支，保证零迁移逐位一致。
    pub fn is_identity(&self) -> bool {
        self.offset == [0.0, 0.0] && self.scale == [1.0, 1.0] && self.rotation == 0.0
    }

    /// 施加到一组 UV（CPU 参考实现）。
    ///
    /// 与 `shader.wgsl::slot_uv` 的公式逐项一致，供离线工具与测试使用：
    /// 着色器侧的契约测试会断言那段 WGSL 仍然写的是同一个矩阵。
    pub fn apply(&self, uv: [f32; 2]) -> [f32; 2] {
        if self.is_identity() {
            return uv;
        }
        let [sx, sy] = self.scale;
        let (sin, cos) = self.rotation.sin_cos();
        [
            sx * cos * uv[0] + sy * sin * uv[1] + self.offset[0],
            -sx * sin * uv[0] + sy * cos * uv[1] + self.offset[1],
        ]
    }

    /// 收敛到有限值：非有限字段按恒等处理，缩放做符号修正与量纲钳制。
    ///
    /// 与 `scene_material` 的第二道收敛同口径 —— 即便调用方绕过导入层
    /// 直接构造，GPU 侧也不会收到 NaN 或 0 缩放（会让整张贴图塌成一点）。
    pub fn sanitized(self) -> Self {
        let fin = |v: f32, d: f32| if v.is_finite() { v } else { d };
        let scl = |v: f32| {
            let v = if v.is_finite() { v } else { 1.0 };
            // 0 会让 UV 塌缩，极小值会把采样推到纹理外的巨大坐标，统一夹到安全区间。
            let v = v.clamp(-UV_SCALE_LIMIT, UV_SCALE_LIMIT);
            if v.abs() < UV_SCALE_MIN {
                // `-0.0` 与 `0.0` 同病（都会让 UV 塌缩），按符号位补到最小可用量级。
                if v.is_sign_negative() {
                    -UV_SCALE_MIN
                } else {
                    UV_SCALE_MIN
                }
            } else {
                v
            }
        };
        Self {
            offset: [
                fin(self.offset[0], 0.0).clamp(-UV_OFFSET_LIMIT, UV_OFFSET_LIMIT),
                fin(self.offset[1], 0.0).clamp(-UV_OFFSET_LIMIT, UV_OFFSET_LIMIT),
            ],
            scale: [scl(self.scale[0]), scl(self.scale[1])],
            rotation: fin(self.rotation, 0.0),
        }
    }
}

impl Default for UvTransform {
    fn default() -> Self {
        Self::IDENTITY
    }
}

/// 平移上限（归一化 UV）。glTF 样例里最大的偏移约 -0.24，给足余量。
pub const UV_OFFSET_LIMIT: f32 = 64.0;
/// 缩放下限（绝对值）。
pub const UV_SCALE_MIN: f32 = 1e-3;
/// 缩放上限（绝对值）。
pub const UV_SCALE_LIMIT: f32 = 256.0;

/// 参与逐槽位 UV 变换的贴图槽位数。必须与 `shader.wgsl` 的
/// `UV_SLOT_*` 常量、`MaterialUniform::tex_uv` 的长度（2 倍）一致。
pub const UV_SLOT_COUNT: usize = 22;

/// 底色贴图（`baseColorTexture`）。
pub const UV_SLOT_BASE_COLOR: usize = 0;
/// 法线贴图（`normalTexture`）。
pub const UV_SLOT_NORMAL: usize = 1;
/// 金属粗糙度贴图（`metallicRoughnessTexture`，G=roughness、B=metallic）。
pub const UV_SLOT_METALLIC_ROUGHNESS: usize = 2;
/// 环境光遮蔽贴图（`occlusionTexture`）。
pub const UV_SLOT_OCCLUSION: usize = 3;
/// 自发光贴图（`emissiveTexture`）。
pub const UV_SLOT_EMISSIVE: usize = 4;
/// 透射贴图（`KHR_materials_transmission.transmissionTexture`）。
pub const UV_SLOT_TRANSMISSION: usize = 5;
/// 体积厚度贴图（`KHR_materials_volume.thicknessTexture`）。
pub const UV_SLOT_THICKNESS: usize = 6;
/// 清漆贴图（`KHR_materials_clearcoat.clearcoatTexture`）。
pub const UV_SLOT_CLEARCOAT: usize = 7;
/// 高光强度贴图（`specularTexture`，取 A 通道乘 `specularFactor`）。
pub const UV_SLOT_SPECULAR: usize = 8;
/// 高光颜色贴图（`specularColorTexture`，取 RGB 乘 `specularColorFactor`）。
pub const UV_SLOT_SPECULAR_COLOR: usize = 9;
/// 绒毛颜色贴图（`sheenColorTexture`，取 RGB 乘 `sheenColorFactor`）。
pub const UV_SLOT_SHEEN_COLOR: usize = 10;
/// 绒毛粗糙度贴图（`sheenRoughnessTexture`，取 A 通道乘 `sheenRoughnessFactor`）。
pub const UV_SLOT_SHEEN_ROUGHNESS: usize = 11;
/// 虹彩贴图（`iridescenceTexture`，R=强度、G=厚度）。
pub const UV_SLOT_IRIDESCENCE: usize = 12;
/// 虹彩厚度贴图（`iridescenceThicknessTexture`，取 G 通道）。
pub const UV_SLOT_IRIDESCENCE_THICKNESS: usize = 13;
/// 各向异性贴图（`KHR_materials_anisotropy.anisotropyTexture`，RG=方向、B=强度）。
pub const UV_SLOT_ANISOTROPY: usize = 14;
/// 清漆粗糙度贴图（`clearcoatRoughnessTexture`，取 G 通道乘 `clearcoatRoughnessFactor`）。
pub const UV_SLOT_CLEARCOAT_ROUGHNESS: usize = 15;
/// 清漆法线贴图（`clearcoatNormalTexture`，切线空间法线，只扰动清漆层）。
pub const UV_SLOT_CLEARCOAT_NORMAL: usize = 16;
/// 漫透射强度贴图（`KHR_materials_diffuse_transmission.diffuseTransmissionTexture`，
/// 取 **A 通道** 乘 `diffuseTransmissionFactor`）。
pub const UV_SLOT_DIFFUSE_TRANSMISSION: usize = 17;
/// 漫透射颜色贴图（`diffuseTransmissionColorTexture`，取 RGB 乘
/// `diffuseTransmissionColorFactor`）。
pub const UV_SLOT_DIFFUSE_TRANSMISSION_COLOR: usize = 18;
/// `KHR_materials_retroreflection` 的 `retroreflectionTexture`（B2）。
pub const UV_SLOT_RETROREFLECTION: usize = 19;
/// 散射强度贴图（`KHR_materials_scatter.scatterStrengthTexture`，取 **A 通道** 乘
/// `scatterStrengthFactor`）—— B4。
pub const UV_SLOT_SCATTER_STRENGTH: usize = 20;
/// 多重散射颜色贴图（`multiscatterColorTexture`，取 RGB 乘
/// `multiscatterColorFactor`，**sRGB 颜色图**）—— B4。
pub const UV_SLOT_MULTISCATTER_COLOR: usize = 21;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apply_matches_spec_matrix() {
        // glTF 规范的行向量矩阵（`uv' = uv · M`）：
        //   | sx·cosθ   sx·sinθ  ox |
        //   | -sy·sinθ  sy·cosθ  oy |
        let t = UvTransform {
            offset: [0.5, 0.25],
            scale: [2.0, 0.5],
            rotation: std::f32::consts::FRAC_PI_2,
        };
        // θ=90°：cos=0, sin=1 → u' = 0.5*v + 0.5，v' = -2.0*u + 0.25
        let out = t.apply([0.2, 0.4]);
        assert!((out[0] - (0.5 * 0.4 + 0.5)).abs() < 1e-6, "{out:?}");
        assert!((out[1] - (-2.0 * 0.2 + 0.25)).abs() < 1e-6, "{out:?}");
    }

    #[test]
    fn rotation_sign_matches_reference_renderer() {
        // TextureTransformMultiTest 的真实参数：offset=(0.705,0.285)、
        // rotation=+90°、scale=0.35，输入是该盒子 TEXCOORD_0 的两个对角
        // (0.18843,0.18843) / (0.81157,0.81157)。
        // 官方 glTF-Sample-Viewer 把它们映射到 (0.771,0.219) / (0.989,0.001)
        // —— TestMap 右上角那一撇，旋转后就是勾。写成 `+rotation` 会落到
        // (0.639,0.351) / (0.421,0.569) 并整幅上下镜像（勾变反斜杠）。
        // 字面量是资产 JSON 数值在当前 f32 精度下的最短往返写法。
        let t = UvTransform {
            offset: [0.705, 0.285_000_06],
            scale: [0.35, 0.35],
            rotation: 1.570_796_4,
        };
        let a = t.apply([0.188_425_27, 0.188_425_27]);
        assert!((a[0] - 0.771).abs() < 1e-3, "{a:?}");
        assert!((a[1] - 0.219).abs() < 1e-3, "{a:?}");
        let b = t.apply([0.811_574_7, 0.811_574_7]);
        assert!((b[0] - 0.989).abs() < 1e-3, "{b:?}");
        assert!((b[1] - 0.001).abs() < 1e-3, "{b:?}");
    }

    #[test]
    fn apply_identity_is_bitwise_passthrough() {
        let uv = [f32::MIN_POSITIVE, -3.5];
        assert_eq!(UvTransform::IDENTITY.apply(uv), uv);
    }

    #[test]
    fn apply_rotation_is_around_origin_not_center() {
        // 绕原点：uv=(0,0) 旋转后仍是 (0,0)；若实现成绕 (0.5,0.5) 中心，
        // 这里会得到 (1,0) —— 图集类资产会因此偏出目标区域。
        let t = UvTransform {
            rotation: std::f32::consts::FRAC_PI_2,
            ..UvTransform::IDENTITY
        };
        let out = t.apply([0.0, 0.0]);
        assert!(out[0].abs() < 1e-6 && out[1].abs() < 1e-6, "{out:?}");
    }

    #[test]
    fn identity_is_default_and_detected() {
        assert_eq!(UvTransform::default(), UvTransform::IDENTITY);
        assert!(UvTransform::IDENTITY.is_identity());
        assert!(!UvTransform {
            offset: [0.5, 0.0],
            ..UvTransform::IDENTITY
        }
        .is_identity());
        assert!(!UvTransform {
            scale: [1.5, 1.5],
            ..UvTransform::IDENTITY
        }
        .is_identity());
        assert!(!UvTransform {
            rotation: 0.3,
            ..UvTransform::IDENTITY
        }
        .is_identity());
    }

    #[test]
    fn sanitize_rejects_non_finite_and_degenerate_scale() {
        let t = UvTransform {
            offset: [f32::NAN, 1e9],
            scale: [0.0, -0.0],
            rotation: f32::INFINITY,
        }
        .sanitized();
        assert_eq!(t.offset[0], 0.0);
        assert_eq!(t.offset[1], UV_OFFSET_LIMIT);
        // 0 与 -0 都会让 UV 塌缩：按符号补到最小可用量级。
        assert!(t.scale[0] > 0.0 && t.scale[1] < 0.0);
        assert!((t.scale[0].abs() - UV_SCALE_MIN).abs() < 1e-9);
        assert_eq!(t.rotation, 0.0);
    }

    #[test]
    fn slot_indices_are_contiguous_and_unique() {
        // 槽位表初始为全恒等，着色器只认 `w` 位的挂载标志；
        // 槽位下标必须与 `shader.wgsl` 的 `UV_SLOT_*` 一一对应。
        let slots = [UvTransform::IDENTITY; UV_SLOT_COUNT];
        assert!(slots.iter().all(UvTransform::is_identity));
        assert_eq!(UV_SLOT_COUNT, 22);
        // 槽位下标两两不同（防止改常量时手滑写重）
        let idx = [
            UV_SLOT_BASE_COLOR,
            UV_SLOT_NORMAL,
            UV_SLOT_METALLIC_ROUGHNESS,
            UV_SLOT_OCCLUSION,
            UV_SLOT_EMISSIVE,
            UV_SLOT_TRANSMISSION,
            UV_SLOT_THICKNESS,
            UV_SLOT_CLEARCOAT,
            UV_SLOT_SPECULAR,
            UV_SLOT_SPECULAR_COLOR,
            UV_SLOT_SHEEN_COLOR,
            UV_SLOT_SHEEN_ROUGHNESS,
            UV_SLOT_IRIDESCENCE,
            UV_SLOT_IRIDESCENCE_THICKNESS,
            UV_SLOT_ANISOTROPY,
            UV_SLOT_CLEARCOAT_ROUGHNESS,
            UV_SLOT_CLEARCOAT_NORMAL,
            UV_SLOT_DIFFUSE_TRANSMISSION,
            UV_SLOT_DIFFUSE_TRANSMISSION_COLOR,
            UV_SLOT_RETROREFLECTION,
            UV_SLOT_SCATTER_STRENGTH,
            UV_SLOT_MULTISCATTER_COLOR,
        ];
        for (i, a) in idx.iter().enumerate() {
            assert_eq!(*a, i);
        }
    }
}
