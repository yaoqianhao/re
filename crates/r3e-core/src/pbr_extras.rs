//! 材质扩展参数（`PbrExtras`）与它的 GPU 打包形态（B1 起多一组漫透射）。
//!
//! 从 `scene_material.rs` 拆出：那边负责「场景材质表」的读写与校验，这里负责
//! 「`KHR_materials_*` 的数值语义 + uniform 分组」。两者改动的原因不同 ——
//! 混在一起时每加一个扩展都要动同一个文件，那个文件也一直顶着 800 行门禁。
//!
//! 分组顺序**就是** `MaterialUniform` 里 `pbr_extras{,2..7}` 与 `diffuse_transmission`
//! 的字段顺序，改这里必须同步 `shader.wgsl` 的 `struct Material`。

use serde::{Deserialize, Serialize};

/// PBR 扩展 uniform 的若干 vec4 打包结果（顺序即 `MaterialUniform::pbr_extras*`）。
pub type PbrExtrasPacked = (
    [f32; 4],
    [f32; 4],
    [f32; 4],
    [f32; 4],
    [f32; 4],
    [f32; 4],
    [f32; 4],
    [f32; 4],
    // B4：`KHR_materials_scatter` 的多重散射颜色（rgb）。
    [f32; 4],
);

/// 与「引用材质」在数值语义上不会漂移：改一个地方，两条路径同时生效。
/// PBR 第二阶段：材质扩展参数（clearcoat / anisotropy / transmission / sheen）。
/// 全部缺省 0 = 关闭，老场景零迁移。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default, rename_all = "camelCase")]
pub struct PbrExtras {
    /// 清漆层强度 0..1。0 = 关闭。
    pub clearcoat: f32,
    /// 清漆层粗糙度 0..1。
    pub clearcoat_roughness: f32,
    /// 清漆层法线贴图缩放（`KHR_materials_clearcoat.clearcoatNormalTexture.scale`，缺省 1.0）。
    pub clearcoat_normal_scale: f32,
    /// 各向异性强度 0..1（0 = 各向同性 GGX）。
    pub anisotropy: f32,
    /// 透射强度 0..1（0 = 不透明）。
    pub transmission: f32,
    /// 折射率 IOR 1..3（缺省 1.5）。
    pub ior: f32,
    /// 布料绒感强度 0..1（glTF 路径 = `sheenColorFactor` 的最大分量）。
    ///
    /// **已不再上传到 uniform**：着色器用 `sheen_color` 任一通道 > 0 判定是否算
    /// Charlie 瓣。字段保留只为 serde 兼容与导入侧作总开关。
    pub sheen: f32,
    /// 绒感粗糙度 0..1。放在 `scatter_color.w`（`pbr_extras1.yzw` 让给了 sheenColor）。
    pub sheen_roughness: f32,
    /// 绒感色调强度 0..1（Disney 风格「绒毛染底色」比例，glTF 无此概念）。
    ///
    /// **已不再上传**：字段保留只为旧场景 JSON 反序列化不报错；旧场景写
    /// `sheenTint: 1.0` 请改成 `sheenColor: [1,1,1]`。
    pub sheen_tint: f32,
    /// `KHR_materials_sheen.sheenColorFactor`（线性 RGB，缺省黑 = 无绒感）。
    ///
    /// 规范里颜色本身就是强度：`[1,0,0]` = 红色绒毛满强度。旧实现把它塌缩成
    /// 最大分量的标量，红绒毛渲染成灰白。连续放在 `pbr_extras2.yzw`，uniform 不涨尺寸。
    pub sheen_color: [f32; 3],
    /// B 级：厚度（世界单位），用于双界面折射与 Beer-Lambert 吸收。0 = 自动（退化为 1）。
    pub thickness: f32,
    /// B 级：衰减颜色（线性 RGB），光在介质中每单位厚度的透射色。缺省白 = 不吸收。
    pub attenuation_color: [f32; 3],
    /// B 级：衰减距离（世界单位），0 = 无限（无吸收）。
    pub attenuation_distance: f32,
    /// B 级：色散强度（规范无上界；spread = dispersion·0.025·(ior-1)），RGB 三通道 IOR 偏移量。
    pub dispersion: f32,
    /// 自发光强度倍率（KHR_materials_emissive_strength）。1 = 不变；缺省 0 表示未声明（按 1 处理）。
    pub emissive_strength: f32,
    /// 各向异性方向角（弧度，KHR_materials_anisotropy.anisotropyRotation）。0 = 原方向。
    pub anisotropy_rotation: f32,
    /// KHR_materials_specular：specularFactor（线性，缺省 1）。
    pub specular_factor: f32,
    /// KHR_materials_specular：specularColorFactor（线性 RGB，缺省白）。
    pub specular_color: [f32; 3],
    /// KHR_materials_iridescence：iridescenceFactor（0..1，缺省 0）。
    pub iridescence: f32,
    /// KHR_materials_iridescence：iridescenceIOR（1..3，缺省 1.3）。
    pub iridescence_ior: f32,
    /// KHR_materials_iridescence：薄膜**最大**厚度（nm，缺省 400）。
    /// 无厚度贴图时它就是实际厚度；有贴图时按 `mix(最小, 最大, tex.g)` 插值。
    pub iridescence_thickness: f32,
    /// KHR_materials_iridescence：薄膜**最小**厚度（nm，缺省 100）。
    /// 只在挂了 `iridescenceThicknessTexture` 时有意义。
    pub iridescence_thickness_min: f32,
    /// KHR_materials_diffuse_transmission：`diffuseTransmissionFactor`（0..1，缺省 0）。
    ///
    /// 语义是「把表面的漫反射贡献按这个比例换成**背光侧**的漫透射」：
    /// 0 = 完全不透明（旧行为），1 = 漫反射全部走背面辐照。
    /// 与 `KHR_materials_transmission`（镜面透射）互相独立，两者同时存在时
    /// 规范让镜面透射优先（见着色器的 `dt_scale *= 1 - transmissionFactor`）。
    pub diffuse_transmission: f32,
    /// KHR_materials_diffuse_transmission：`diffuseTransmissionColorFactor`（线性 RGB，
    /// 缺省白）。漫透射光被介质染成的颜色 —— 只调制透射项，不影响正面漫反射。
    pub diffuse_transmission_color: [f32; 3],
    /// KHR_materials_retroreflection：`retroreflectionFactor`（0..1，缺省 0）。
    ///
    /// 反射方向与视线方向的关系被翻过来：普通镜面沿 `reflect(-v, n)` 采环境，
    /// 回反射材料沿**接近视线**的方向采（光沿原路返回），于是迎面打光时整片发亮。
    /// 与其它扩展不同，它没有单独的 uniform 组 —— `pbr_extras7` 里只有 x
    /// （薄膜厚度下界）有含义，y/z/w 一直空着，正好放这一个标量，
    /// `MaterialUniform` 因此不用再涨尺寸（涨一次要同步十几个布局断言）。
    pub retroreflection: f32,
    /// `KHR_materials_scatter.scatterStrengthFactor`（0..1，缺省 0 = 关闭）。
    ///
    /// 混在 `specular_btdf` 与 `scatter_bsdf` 之间的权重：0 等价于「没有这个扩展」，
    /// 1 表示透射能量全部改由散射 BSDF 带走。**没有 `KHR_materials_transmission`
    /// 时它不起作用**（规范依赖），所以着色器把它与 transmission 因子相乘后再用。
    pub scatter_strength: f32,
    /// `KHR_materials_scatter.scatterAnisotropy`（-1..1，缺省 0）。
    ///
    /// 一个参数控制两件事：薄壁模式下决定能量在两个半球的分割
    /// （前向 `(1+g)/2` / 后向 `(1-g)/2`），体积模式下是相位函数的各向异性。
    /// 样例里树叶与海报都是 0.999，即「几乎全部前向」。
    pub scatter_anisotropy: f32,
    /// `KHR_materials_scatter.multiscatterColorFactor`（线性 RGB，缺省白）。
    ///
    /// 薄壁模式下是**透射光的表面色调**（与 base color 无关）；体积模式下是
    /// 多重散射反照率 ρ_ms。两种模式都只调制散射项本身。
    pub multiscatter_color: [f32; 3],
}
impl Default for PbrExtras {
    fn default() -> Self {
        Self {
            clearcoat: 0.0,
            clearcoat_roughness: 0.0,
            clearcoat_normal_scale: 1.0,
            anisotropy: 0.0,
            transmission: 0.0,
            ior: 1.5,
            sheen: 0.0,
            sheen_roughness: 0.0,
            sheen_tint: 0.0,
            sheen_color: [0.0; 3],
            thickness: 0.0,
            attenuation_color: [1.0, 1.0, 1.0],
            attenuation_distance: 0.0,
            dispersion: 0.0,
            emissive_strength: 1.0,
            anisotropy_rotation: 0.0,
            specular_factor: 1.0,
            specular_color: [1.0, 1.0, 1.0],
            iridescence: 0.0,
            iridescence_ior: 1.3,
            iridescence_thickness: 400.0,
            iridescence_thickness_min: 100.0,
            diffuse_transmission: 0.0,
            diffuse_transmission_color: [1.0, 1.0, 1.0],
            retroreflection: 0.0,
            scatter_strength: 0.0,
            scatter_anisotropy: 0.0,
            multiscatter_color: [1.0, 1.0, 1.0],
        }
    }
}
impl PbrExtras {
    pub fn is_neutral(&self) -> bool {
        self.clearcoat <= 0.0
            && (self.clearcoat_normal_scale - 1.0).abs() <= 1e-6
            && self.anisotropy <= 0.0
            && self.transmission <= 0.0
            && (self.ior - 1.5).abs() <= 1e-6
            && self.sheen <= 0.0
            && self.sheen_color.iter().all(|c| *c <= 0.0)
            && self.dispersion <= 0.0
            && (self.emissive_strength - 1.0).abs() <= 1e-6
            && self.anisotropy_rotation.abs() <= 1e-6
            && (self.specular_factor - 1.0).abs() <= 1e-6
            && self.specular_color.iter().all(|c| (*c - 1.0).abs() <= 1e-6)
            && self.iridescence <= 0.0
            && self.diffuse_transmission <= 0.0
            && self.retroreflection <= 0.0
            && self.scatter_strength <= 0.0
    }
    pub fn pack(&self) -> PbrExtrasPacked {
        let c = |v: f32, lo: f32, hi: f32| if v.is_finite() { v.clamp(lo, hi) } else { 0.0 };
        (
            [
                c(self.clearcoat, 0., 1.),
                c(self.clearcoat_roughness, 0., 1.),
                c(self.anisotropy, 0., 1.),
                c(self.transmission, 0., 1.),
            ],
            [
                c(self.ior, 1., 3.),
                // yzw = sheenColor.rgb（连续三通道；旧 `sheen` 标量与 `sheen_tint`
                // 不再上传，见字段注释）。着色器用任一通道 > 0 判定是否算 Charlie 瓣。
                c(self.sheen_color[0], 0., 1.),
                c(self.sheen_color[1], 0., 1.),
                c(self.sheen_color[2], 0., 1.),
            ],
            [
                c(self.thickness, 0., 1e4),
                c(self.attenuation_color[0], 0., 1.),
                c(self.attenuation_color[1], 0., 1.),
                c(self.attenuation_color[2], 0., 1.),
            ],
            [
                c(self.attenuation_distance, 0., 1e4),
                c(self.dispersion, 0., 1e3),
                c(self.emissive_strength, 0., 100.),
                c(
                    self.anisotropy_rotation,
                    -std::f32::consts::TAU,
                    std::f32::consts::TAU,
                ),
            ],
            [
                c(self.specular_factor, 0., 1.),
                // 规范允许 specularColorFactor 分量 > 1（SpecularSilkPouf = [10,0.6,0]）：
                // 参考 getSpecularInfo 是 `min(iorF0 * colorFactor * tex, 1.0)`，因子不封顶，
                // 着色器再钳到 1。这里只挡负值/非有限值。
                c(self.specular_color[0], 0., 1e4),
                c(self.specular_color[1], 0., 1e4),
                c(self.specular_color[2], 0., 1e4),
            ],
            [
                c(self.iridescence, 0., 1.),
                c(self.iridescence_ior, 1., 3.),
                c(self.iridescence_thickness, 0., 1e4),
                // w 保留：KHR_materials_unlit 开关在 material.rs 装配时写入，pack 不碰。
                0.0,
            ],
            [
                // y = 回反射强度（KHR_materials_retroreflection）；
                // z / w = 散射强度与各向异性（KHR_materials_scatter）——
                // 这两个都是 0..1 的标量，正好填满这组一直空着的两个尾位。
                // 各向异性的合法区间是 [-1, 1]（负值 = 后向散射），不能当 0..1 钳。
                c(self.iridescence_thickness_min, 0., 1e4),
                c(self.retroreflection, 0., 1.),
                c(self.scatter_strength, 0., 1.),
                c(self.scatter_anisotropy, -1., 1.),
            ],
            [
                // 漫透射：x = factor，yzw = 颜色因子。缺省 (0, 1, 1, 1)
                // → 不参与混合，旧资产逐像素一致。
                c(self.diffuse_transmission, 0., 1.),
                c(self.diffuse_transmission_color[0], 0., 1.),
                c(self.diffuse_transmission_color[1], 0., 1.),
                c(self.diffuse_transmission_color[2], 0., 1.),
            ],
            [
                // B4 散射颜色：rgb = multiscatterColorFactor（缺省白），w = sheenRoughness
                // （从 pbr_extras2.z 挪过来给 sheenColor.g 让位）。
                // 缺省值必须是白而不是黑 —— 黑会在「因子 > 0 但没写颜色」的
                // 资产上把散射抹成零，比不接还难查。
                c(self.multiscatter_color[0], 0., 1.),
                c(self.multiscatter_color[1], 0., 1.),
                c(self.multiscatter_color[2], 0., 1.),
                c(self.sheen_roughness, 0., 1.),
            ],
        )
    }
}
