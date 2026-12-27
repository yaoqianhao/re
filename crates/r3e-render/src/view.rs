//! 光学可见性频道（C21/C23，契约 §6.6）的视图过滤上下文与多视图描述。
//!
//! 判定统一为 `node.visible && node.channels ∩ view_channels ≠ ∅`（[`r3e_core::channel_visible`]），
//! 灯光（方向光与局部光）同样按 `channels ∩ view_channels ≠ ∅` 裁剪。
//!
//! 单活动 viewer 由 `Renderer::view_channels` 提供掩码；多视角/分屏时由
//! `Renderer::set_views` 传入每个 [`RenderView`]（各自相机 + 频道掩码 +
//! 归一化 [`Viewport`]），渲染器逐视图独立收集/光照/阴影再合成到各自区域。
//! [`collect_view`] / [`collect_views`] 提供不开窗口的纯 CPU 收集快照，供测试与诊断。

use r3e_core::{Camera, ChannelMask, ChannelRegistry, Light, LocalLight, Node, Scene};

/// 单个视图的光学频道过滤上下文：掩码 + 与场景一致的频道注册表。
#[derive(Debug, Clone)]
pub struct ViewFilter {
    /// 本视图 `view_channels`（`"*"` = [`ChannelMask::ALL`]）。
    pub channels: ChannelMask,
    /// 频道注册表（与物理/运行时同一 `ChannelRegistry::from_scene` 口径）。
    pub registry: ChannelRegistry,
}

impl ViewFilter {
    pub fn new(channels: ChannelMask, registry: ChannelRegistry) -> Self {
        Self { channels, registry }
    }

    /// 从场景构建（注册表含节点 + 方向光 + 局部光频道）。
    pub fn for_scene(scene: &Scene, channels: ChannelMask) -> Self {
        Self::new(channels, scene.channel_registry())
    }

    /// 单个节点在本视图是否可见（`visible` 与频道交集同时满足）。
    pub fn node_visible(&self, node: &Node) -> bool {
        r3e_core::channel_visible(node, self.channels, &self.registry)
    }

    /// 某组频道是否与本视图有交集（灯光等非节点对象共用）。
    pub fn channels_visible(&self, channels: &[String]) -> bool {
        r3e_core::channels_visible(channels, self.channels, &self.registry)
    }

    /// 本视图的可见节点列表（主网格/蒙皮 draw 候选，顺序与场景迭代一致）。
    pub fn visible_nodes<'a>(&self, scene: &'a Scene) -> Vec<&'a Node> {
        scene
            .iter()
            .filter(|node| self.node_visible(node))
            .collect()
    }

    /// 本视图的阴影投射节点列表：引擎里所有可见节点都是遮挡体
    /// （`None`/`Solid` 等碰撞门类不约束阴影，只有频道与 `visible` 决定）。
    pub fn shadow_casters<'a>(&self, scene: &'a Scene) -> Vec<&'a Node> {
        self.visible_nodes(scene)
    }

    /// 本视图可见的局部光源（与 `channels ∩ view_channels ≠ ∅` 的灯，保持场景顺序）。
    pub fn visible_local_lights<'a>(&self, scene: &'a Scene) -> Vec<&'a LocalLight> {
        scene
            .lights
            .iter()
            .filter(|light| self.channels_visible(&light.channels))
            .collect()
    }

    /// 方向光是否在本视图可见。
    pub fn directional_light_visible(&self, light: &Light) -> bool {
        self.channels_visible(&light.channels)
    }

    /// 本视图生效的方向光：频道不匹配时关闭主光与阴影，环境光保持全局共享。
    pub fn effective_directional_light(&self, light: &Light) -> Light {
        let mut out = light.clone();
        if !self.directional_light_visible(light) {
            out.intensity = 0.0;
            out.shadow.enabled = false;
        }
        out
    }
}

impl Default for ViewFilter {
    fn default() -> Self {
        Self::new(ChannelMask::DEFAULT, ChannelRegistry::new())
    }
}

/// 像素空间矩形（左闭右开，已夹到目标尺寸内）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PixelRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl PixelRect {
    pub fn is_empty(self) -> bool {
        self.width == 0 || self.height == 0
    }
}

/// 归一化视口矩形（原点左上，`x/y/width/height ∈ [0, 1]`，与 UI/纹理坐标同向）。
///
/// 分屏布局只需把多个 [`Viewport`] 交给各 [`RenderView`]；构造与 `sanitized`
/// 都会夹紧越界/非有限值，空视口由渲染器跳过。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Viewport {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Viewport {
    /// 全屏视口。
    pub const FULL: Self = Self {
        x: 0.0,
        y: 0.0,
        width: 1.0,
        height: 1.0,
    };

    /// 构造并夹紧到合法范围（非有限值按 0 处理，右边/下边不越出 1）。
    pub fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
        .sanitized()
    }

    /// 夹紧到 `[0, 1]` 且不越界；宽/高非正或非有限时为空视口。
    pub fn sanitized(self) -> Self {
        let clean = |v: f32| {
            if v.is_finite() {
                v.clamp(0.0, 1.0)
            } else {
                0.0
            }
        };
        let x = clean(self.x);
        let y = clean(self.y);
        let width = clean(self.width).min(1.0 - x);
        let height = clean(self.height).min(1.0 - y);
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub fn is_empty(self) -> bool {
        let s = self.sanitized();
        s.width <= 0.0 || s.height <= 0.0
    }

    /// 左右等分（分屏双人：左人、右人）。
    pub fn split_horizontal() -> [Self; 2] {
        [Self::left_half(), Self::right_half()]
    }

    /// 上下等分（分屏双人：上人、下人）。
    pub fn split_vertical() -> [Self; 2] {
        [Self::top_half(), Self::bottom_half()]
    }

    pub fn left_half() -> Self {
        Self::new(0.0, 0.0, 0.5, 1.0)
    }

    pub fn right_half() -> Self {
        Self::new(0.5, 0.0, 0.5, 1.0)
    }

    pub fn top_half() -> Self {
        Self::new(0.0, 0.0, 1.0, 0.5)
    }

    pub fn bottom_half() -> Self {
        Self::new(0.0, 0.5, 1.0, 0.5)
    }

    /// 归一化矩形 → 像素矩形（四舍五入并夹到目标尺寸内；相邻等分无缝隙）。
    pub fn pixel_rect(self, target: (u32, u32)) -> PixelRect {
        let s = self.sanitized();
        let tw = target.0 as f32;
        let th = target.1 as f32;
        let x0 = (s.x * tw).round().clamp(0.0, tw) as u32;
        let y0 = (s.y * th).round().clamp(0.0, th) as u32;
        let x1 = ((s.x + s.width) * tw).round().clamp(x0 as f32, tw) as u32;
        let y1 = ((s.y + s.height) * th).round().clamp(y0 as f32, th) as u32;
        PixelRect {
            x: x0,
            y: y0,
            width: x1 - x0,
            height: y1 - y0,
        }
    }
}

impl Default for Viewport {
    fn default() -> Self {
        Self::FULL
    }
}

/// 多视图/分屏的单个渲染视图：独立相机 + 独立频道掩码 + 独立视口。
#[derive(Debug, Clone, Copy)]
pub struct RenderView {
    pub camera: Camera,
    pub channels: ChannelMask,
    pub viewport: Viewport,
}

impl RenderView {
    /// 全屏视图（默认视口）。
    pub fn new(camera: Camera, channels: ChannelMask) -> Self {
        Self {
            camera,
            channels,
            viewport: Viewport::FULL,
        }
    }

    pub fn with_viewport(mut self, viewport: Viewport) -> Self {
        self.viewport = viewport.sanitized();
        self
    }

    pub fn with_channels(mut self, channels: ChannelMask) -> Self {
        self.channels = channels;
        self
    }

    /// 本视图的过滤上下文（独立的一份 [`ViewFilter`]）。
    pub fn filter(&self, scene: &Scene) -> ViewFilter {
        ViewFilter::for_scene(scene, self.channels)
    }

    /// 本视图的 CPU 收集快照。
    pub fn collect(&self, scene: &Scene) -> ViewCollection {
        collect_view(scene, *self)
    }

    /// 以目标尺寸换算本视图宽高比后的相机副本（通过视口裁切时保持正确纵横比）。
    pub fn camera_for_viewport(&self, target: (u32, u32)) -> Camera {
        let rect = self.viewport.pixel_rect(target);
        let mut camera = self.camera;
        if rect.width > 0 && rect.height > 0 {
            camera.aspect = rect.width as f32 / rect.height as f32;
        }
        camera
    }
}

/// 单个视图的纯 CPU 收集结果：独立过滤后的物件 / 阴影投射 / 灯光 / 视野。
///
/// 字段顺序与场景迭代一致，可直接用于分屏隔离断言与诊断展示。
#[derive(Debug, Clone)]
pub struct ViewCollection {
    pub channels: ChannelMask,
    pub viewport: Viewport,
    pub filter: ViewFilter,
    /// 通过 `visible && channels ∩ view_channels ≠ ∅` 的节点名（主网格/蒙皮候选）。
    pub visible_nodes: Vec<String>,
    /// 本视图阴影投射节点名（与可见节点同源，独立于其它视图）。
    pub shadow_casters: Vec<String>,
    /// 本视图可见局部光源名（按场景顺序）。
    pub local_lights: Vec<String>,
    /// 方向光频道是否与本视图有交集。
    pub directional_visible: bool,
    /// 本视图生效方向光（不匹配时主光/阴影关闭，环境光全局保留）。
    pub effective_light: Light,
}

impl ViewCollection {
    pub fn visible_count(&self) -> usize {
        self.visible_nodes.len()
    }

    pub fn shadow_caster_count(&self) -> usize {
        self.shadow_casters.len()
    }

    pub fn local_light_count(&self) -> usize {
        self.local_lights.len()
    }
}

/// 对单个视图做独立收集（纯 CPU，不触碰 GPU）。
pub fn collect_view(scene: &Scene, view: RenderView) -> ViewCollection {
    let view = RenderView {
        viewport: view.viewport.sanitized(),
        ..view
    };
    let filter = view.filter(scene);
    let visible_nodes = filter
        .visible_nodes(scene)
        .into_iter()
        .map(|node| node.name.clone())
        .collect();
    let shadow_casters = filter
        .shadow_casters(scene)
        .into_iter()
        .map(|node| node.name.clone())
        .collect();
    let local_lights = filter
        .visible_local_lights(scene)
        .into_iter()
        .map(|light| light.key.clone())
        .collect();
    let effective_light = filter.effective_directional_light(&scene.light);
    ViewCollection {
        channels: filter.channels,
        viewport: view.viewport,
        directional_visible: filter.directional_light_visible(&scene.light),
        filter,
        visible_nodes,
        shadow_casters,
        local_lights,
        effective_light,
    }
}

/// 对一组视图逐一做独立收集（顺序与入参一致）。
pub fn collect_views(scene: &Scene, views: &[RenderView]) -> Vec<ViewCollection> {
    views
        .iter()
        .map(|view| collect_view(scene, *view))
        .collect()
}
