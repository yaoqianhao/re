//! 应用层：窗口、事件循环、主循环、终端指令与脚本热重载。

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{mpsc, Arc};
use std::time::{Instant, SystemTime};

use crate::asset_scene::*;
use gilrs::{Axis, Button};
use glam::Vec3;
use r3e_asset::AssetLibrary;
use r3e_audio::{Audio, ListenerPose};
use r3e_core::envmap::{self, EnvironmentMapSettings, HdrImage};
use r3e_core::input::{
    key_from_char, InputState, KeyCode, MOUSE_BACK, MOUSE_FORWARD, MOUSE_LEFT, MOUSE_MIDDLE,
    MOUSE_RIGHT, PAD_AXIS_COUNT, PAD_BACK, PAD_BUTTON_COUNT, PAD_LEFT_X, PAD_LEFT_Y, PAD_LT,
    PAD_RIGHT_X, PAD_RIGHT_Y, PAD_RT, PAD_START,
};
use r3e_core::mesh::TextureImage;
use r3e_core::{
    AlignProbe, AnimDecl, LocomotionKind, MeshAabbCache, MeshData, MeshProvider, MeshRef, NodeId,
    Scene, SceneArchive, SceneCommand, SceneStack, StackEntry, UiInteraction,
};
use r3e_doc::{mix_u64, Document, FNV_OFFSET};
use r3e_physics::{Physics, PhysicsConfig};
use r3e_render::ui::UiImageProvider;
use r3e_render::Renderer;
use r3e_script::ScriptHost;

use crate::capture::{absolute_path, capture_to_file};
use crate::physics_sync::PhysicsSync;
use crate::port::{EditorService, EngineAccess};
use crate::scene_material_import;
use crate::terrain_draw::{sync as sync_terrain, TerrainDrawer};
use crate::time::{FrameTimeWindow, FRAME_TIME_WINDOW};
use winit::application::ApplicationHandler;
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::ActiveEventLoop;
use winit::keyboard::{Key, KeyCode as WinitKeyCode, NamedKey, PhysicalKey};
use winit::window::{Window, WindowId};

mod cli_options;
mod combat_fx_drive;
mod particle_api;
mod quality_capture_guard;

#[path = "preview_stream.rs"]
mod preview_stream;

/// UI 图片加载器：把「按路径取图」接到 r3e-asset 的解码链路（png / jpg / tga / bmp）。
///
/// 渲染层不碰文件 IO，所有解码都发生在 CPU 侧，失败只记一次（见 `UiPass`）。
struct FsUiImageProvider {
    /// 项目根：Android 的 cwd 是 `/`，场景里的相对图片路径必须按项目根解析，
    /// 否则会全部 miss 退成纯色块。桌面 cwd 通常就是项目根，此字段只是兜底。
    root: PathBuf,
}

impl UiImageProvider for FsUiImageProvider {
    fn load_ui_image(&self, path: &str) -> Result<TextureImage, String> {
        // 相对路径依次尝试：工作目录（桌面）→ 项目根（Android）→ 可执行文件同目录。
        let candidate = Path::new(path);
        let resolved = if candidate.is_absolute() || candidate.exists() {
            candidate.to_path_buf()
        } else if self.root.join(path).exists() {
            self.root.join(path)
        } else {
            match std::env::current_exe()
                .ok()
                .and_then(|exe| exe.parent().map(|dir| dir.join(path)))
                .filter(|p| p.exists())
            {
                Some(p) => p,
                None => candidate.to_path_buf(),
            }
        };
        r3e_asset::load_texture_image(&resolved)
            .ok_or_else(|| format!("无法解码 UI 图片 `{}`", resolved.display()))
    }
}

/// 场景文件缺失时的兜底场景，保证引擎任何情况下都能启动。
const FALLBACK_SCENE: &str = include_str!("../../../assets/scene.json");

const MOVE_SPEED: f32 = 6.0;
/// 鼠标拖拽转视角的灵敏度（度 / 像素）。
const MOUSE_ORBIT_SENS: f32 = 0.28;
/// 鼠标右键拖拽平移的灵敏度系数（随相机距离缩放）。
const MOUSE_PAN_SENS: f32 = 0.0016;
/// 一帧内与相机移动相关的按键快照：键盘真源在 `InputState::keyboard`（脚本共享），
/// 这里只在一帧开头取一次，避免相机计算过程中反复 borrow。
#[derive(Debug, Clone, Copy, Default)]
struct MoveKeys {
    forward: bool,
    back: bool,
    left: bool,
    right: bool,
    up: bool,
    down: bool,
}

impl MoveKeys {
    fn is_empty(self) -> bool {
        !(self.forward || self.back || self.left || self.right || self.up || self.down)
    }
}

/// 手柄右摇杆转视角（度 / 秒）。
const PAD_ORBIT_SPEED: f32 = 150.0;
/// 手柄扳机推拉速度（每秒缩放比例）。
const PAD_ZOOM_SPEED: f32 = 1.6;

/// 手柄按键索引 → gilrs 按键（与 r3e-core 的索引约定一一对应）。
const PAD_BUTTON_MAP: [Option<Button>; PAD_BUTTON_COUNT] = [
    Some(Button::South),
    Some(Button::East),
    Some(Button::West),
    Some(Button::North),
    Some(Button::LeftTrigger),
    Some(Button::RightTrigger),
    Some(Button::Select),
    Some(Button::Start),
    Some(Button::Mode),
    Some(Button::LeftThumb),
    Some(Button::RightThumb),
    Some(Button::DPadUp),
    Some(Button::DPadDown),
    Some(Button::DPadLeft),
    Some(Button::DPadRight),
    None,
];

/// 手柄轴索引 → gilrs 轴。
const PAD_AXIS_MAP: [Option<Axis>; PAD_AXIS_COUNT] = [
    Some(Axis::LeftStickX),
    Some(Axis::LeftStickY),
    Some(Axis::RightStickX),
    Some(Axis::RightStickY),
    Some(Axis::LeftZ),
    Some(Axis::RightZ),
    None,
    None,
];

/// 命令行物理选项。`None` 表示「该层不发言」，交由场景文件与默认值决定。
/// headless 固定步长：60Hz。
///
/// 与常见显示刷新一致，脚本里按帧累积的行为（cd 计时、动画采样）在无头与有窗
/// 两条路径上走同一套数值，不会因为无头跑得快而得到不同的物理轨迹。
pub const HEADLESS_FIXED_DT: f32 = 1.0 / 60.0;

/// 无窗口运行的结果。
///
/// `fingerprint` 是「这一帧的世界长什么样」的摘要：M0 之后所有解耦改动都可以靠
/// 「600 帧后指纹不变」来证明自己只改了结构、没改行为。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HeadlessReport {
    /// 实际推进的逻辑帧数（暂停跳过的不算）。
    pub frames: u64,
    /// 模拟累计时间（秒），等于 `frames × dt`。
    pub sim_seconds: f64,
    /// 结束时场景里的物件数。
    pub scene_nodes: usize,
    /// 结束时活动相机位置。
    pub camera: [f32; 3],
    /// 世界指纹（FNV-1a over 帧数 / 时间 / 相机 / 物件数）。
    pub fingerprint: u64,
}

impl std::fmt::Display for HeadlessReport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "headless: {} 帧 / {:.3}s | 物件 {} | 相机 ({:.3}, {:.3}, {:.3}) | fingerprint {:016x}",
            self.frames,
            self.sim_seconds,
            self.scene_nodes,
            self.camera[0],
            self.camera[1],
            self.camera[2],
            self.fingerprint
        )
    }
}

// 指纹混入统一走 `r3e_doc::mix_u64`：全仓只保留一份 FNV 实现（M0-S4 P1）。

#[derive(Debug, Clone, Default)]
pub struct CliOptions {
    pub particle_effect: Option<PathBuf>,
    pub particle_node: Option<String>,
    pub particle_backend: Option<String>,
    pub quality_capture: Option<PathBuf>,
    pub quality_instances: Option<usize>,
    pub physics: Option<bool>,
    pub backend: Option<String>,
    pub gravity: Option<[f32; 3]>,
    pub ground: Option<f32>,
    /// `--ccd on|off`：逐刚体 CCD 的缺省值（场景里逐物件的 `physics.ccd` 仍优先）。
    pub ccd: Option<bool>,
    /// `--asset <fbx>`（可重复）：启动时导入并 spawn 的静态资产。
    pub assets: Vec<PathBuf>,
    /// `--assets-root <dir>`：场景 `assets` 段内相对路径的解析根目录。
    ///
    /// 不指定时按场景文件所在目录解析（历史行为）；指定后资产可放在与场景
    /// 文件无关的目录里，便于场景文件随手换位置、公共资产集中管理。
    pub assets_root: Option<PathBuf>,
    /// `--dump-asset <fbx>`：只做导入并打印报告，不创建窗口。
    pub dump_asset: Option<PathBuf>,
    /// `--dump-anim <fbx>`：打印动画栈的采样表后退出（P3 的数值验收手段）。
    pub dump_anim: Option<PathBuf>,
    /// `--save-scene <json>`：读入场景后按引擎写法保存到该路径并退出（无窗口）。
    pub save_scene: Option<PathBuf>,
    /// `--anim-clip <name>`：配合 `--dump-anim` 只看某个片段。
    pub anim_clip: Option<String>,
    /// `--show-bones`：把骨架节点画成小方块，用于肉眼确认 P3 的节点动画。
    pub show_bones: bool,
    /// `--run-seconds <s>`：窗口运行指定秒数后自动退出（无人值守验证用）。
    pub run_seconds: Option<f32>,
    /// `--font <path>`（可重复）：覆盖文本通道的字体集，第一个文件优先匹配字形。
    ///
    /// 不指定时渲染层自动按平台常见路径找中文字体（`msyh.ttc` 等），
    /// 所以默认就能画中文；这里用于明确指定字形更好看的字体或图标字体。
    pub fonts: Vec<PathBuf>,
    /// `--rpc-port <port>`：编辑器桥监听端口（0 = 由系统分配）；`None` = 不启动桥。
    pub rpc_port: Option<u16>,
    /// `--rpc-token <token>`：握手令牌，客户端必须原样带回（缺省不校验）。
    pub rpc_token: Option<String>,
    /// `--rpc-max-per-frame <n>`：每帧最多消化的编辑器请求数（默认 8）。
    pub rpc_max_per_frame: Option<usize>,
    /// `--window-size WxH`：**物理像素**尺寸（不乘 DPI 缩放）。
    ///
    /// 视觉回归的基准图是按像素比的，逻辑尺寸在不同缩放下会拍出不同分辨率，
    /// 所以这里刻意用 `PhysicalSize`：1280x720 在任何 DPI 下都是 1280x720 像素。
    pub window_size: Option<(u32, u32)>,
    /// `--capture-frame <png>`：跑到第 N 帧后截一张图落盘并退出（无人值守产图）。
    pub capture_frame: Option<PathBuf>,
    /// `--capture-after <n>`：配合 `--capture-frame`，第几帧之后截（默认 2 帧）。
    ///
    /// 至少 1 帧：首帧里后处理的累积目标与字形图集还没热起来，拍下来不稳定。
    pub capture_after: Option<u32>,
    /// `--headless-frames <n>`：不开窗口、不建 GPU 资源，按固定步长空跑 n 帧后退出。
    ///
    /// 这是 M0 的可验证地基：CI 与本地都能在**没有显卡**的机器上验证
    /// 「脚本 → 物理 → 世界矩阵」这条链路真的在推进，而不是只验证「能编译」。
    pub headless_frames: Option<u64>,
    /// `--time-scale <x>`：模拟时间缩放（0.25 = 四分之一速慢放，2 = 双速）。
    ///
    /// 阶段 3 标杆播放要求的慢放/快放实现：缩放的是**模拟推进的 dt**（脚本、
    /// 物理、粒子全部同步变慢），不缩放墙钟——渲染仍按显示器节奏跑，只是
    /// 仿真时间流逝变慢。1.0 = 不缩放；≤0 视为无效（回退 1.0）。
    pub time_scale: Option<f32>,
    /// `--fixed-dt <seconds>`：固定仿真步长（回归抓帧用，墙钟负载不影响动画相位）。
    pub fixed_dt: Option<f32>,
    /// `--preview-stream`：把每帧画面以二进制帧写给启动器，供内嵌显示。
    ///
    /// 窗口仍然创建（GPU 设备要从窗口的 surface 拿），但**全程隐藏**，
    /// 画面一帧都不呈现到窗口上——用户只看到启动器里的那一块。
    pub preview_stream: bool,
    /// `--preview-port <port>`：启动器监听的端口，引擎连 127.0.0.1 发帧。
    pub preview_port: Option<u16>,
    /// `--preview-fps <n>`：预览流的目标帧率（缺省 30）。
    pub preview_fps: Option<u32>,
    /// `--motion-writeback script|host`：动作运动模板写回模式（P2，默认 script）。
    pub motion_writeback: Option<String>,
    /// `--motion-contact-rotation [on|off]`：开启/关闭接触旋转（默认关，C8）。
    pub motion_contact_rotation: Option<bool>,
}

pub struct EngineApp {
    scene_path: PathBuf,
    script_path: PathBuf,
    /// 项目根（`Parsed.root`）：UI 图片等「项目根相对」路径的解析锚点。
    /// Android 的 cwd 是 `/`，必须显式持有，不能依赖工作目录。
    pub(crate) project_root: PathBuf,

    window: Option<Arc<Window>>,
    renderer: Option<Renderer>,
    particles: crate::particle::ParticleSystem,
    particle_scene_rebuilt: Rc<Cell<bool>>,

    scene: Rc<RefCell<Document>>,
    physics: Rc<RefCell<Physics>>,
    scripts: ScriptHost,
    /// 动作运动能力面句柄（P2）：每帧同步主视角 actor 的视野频道给 renderer。
    motion: Rc<dyn r3e_core::host::ActionMotionHost>,
    /// 战斗判定能力面句柄（H2）：每帧脚本之后驱动帧末自动结算。
    combat: Rc<dyn r3e_core::host::CombatHost>,
    /// 命中特效运行时（H4）：消费命中表现描述符，产出粒子/音效/震屏/手柄震动计划。
    combat_fx: Rc<crate::combat_fx::CombatFxRuntime>,
    /// 命中粒子池（H4）：资产缓存 + 同 key/全局上限 + TTL。
    fx_particles: crate::combat_fx_pool::FxParticlePool,
    /// 最近一次手柄震动效果（保持存活直到播完）。
    rumble_effect: Option<gilrs::ff::Effect>,
    script_load_error: Option<String>,
    /// 音频门面（非空间化）。无设备时内部已是静默后端，这里是同一份句柄的 app 侧引用，
    /// 主循环每帧驱动 `update()` 回收播完的实例。
    audio: Rc<RefCell<Audio>>,
    /// 输入快照：app 层写入，脚本层读取。
    input: Rc<RefCell<InputState>>,
    /// 手柄子系统；初始化失败时为 None（引擎其余功能不受影响）。
    gilrs: Option<gilrs::Gilrs>,
    /// 光标是否已有有效位置（首个 CursorMoved 之前不算位移）。
    cursor_valid: bool,
    /// UI 指针交互状态（与脚本宿主共享同一份 `Rc`）：主循环每帧推进它，
    /// 脚本侧 `ui_events()` / `ui_hover()` / `ui_hit()` 读这份，相机拖动也靠它判「点的是 UI 还是场景」。
    ui_interaction: Rc<RefCell<UiInteraction>>,
    /// 场景栈（扩展十八 B）：与脚本宿主共享同一份 `Rc`。
    /// **宿主独占写**（压栈 / 回退 / 读档都在 [`EngineApp::apply_scene_command`] 里帧首做），
    /// 每层存"离开时的样子"（源文本 + 运行时快照），切走再切回不必重跑整局。
    scene_stack: Rc<RefCell<SceneStack>>,
    /// 网格包围盒表（扩展三十四）：同样是**宿主独占写**——每帧把场景实际引用到的网格
    /// 登记进来，脚本的 `pick_at` 只读；盒子走渲染层缓存，所以是查表不是扫顶点。
    pick_bounds: Rc<RefCell<MeshAabbCache>>,
    /// 网格水体求解场快照（Phase 3）：物理推进后填充，脚本与渲染共用同一份。
    fluid_fields: Rc<RefCell<Vec<r3e_core::FluidField>>>,
    /// Phase 5：耦合场统计（与脚本宿主共享同一份 Rc，脚本 `fluid_smoke_info` 只读）。
    fluid_coupling_stats: Rc<RefCell<r3e_core::FluidCouplingStats>>,

    last_frame: Instant,
    last_watch: Instant,
    time: f64,
    frame_index: u64,
    paused: bool,
    /// 暂停菜单用的场景世界暂停：冻结物理 / 动画 / 行为图 / 相机输入 / 粒子，
    /// 但脚本仍逐帧运行（暂停菜单本身要响应按键与点击）；切场景时自动恢复。
    world_paused: bool,
    /// 触屏手势路由与虚拟控件缓存（无触摸时不产生任何 UI 节点）。
    touch: app_touch::TouchRouter,
    touch_overlay_cache: Vec<r3e_core::ui::UiElement>,
    last_dt_ms: f32,
    /// P0-4：最近若干帧的帧时间环形缓冲（`engine.stats` 的分位从此而来）。
    frame_times: FrameTimeWindow,
    console: mpsc::Receiver<String>,
    scene_mtime: Option<SystemTime>,
    /// 场景刚体重绑的判重状态（世代号 + 结构摘要）；规则见 [`crate::physics_sync`]。
    physics_sync: PhysicsSync,
    /// 已导入的外部资产（渲染层通过 `Renderer::set_asset_library` 取得只读引用）。
    ///
    /// 用 `Rc<RefCell<_>>` 而非裸 `Arc`：场景热重载可能改 `assets` 段，需要就地换库，
    /// 同时让场景重建回调看到的是**换库之后**的同一份资产。
    assets: Rc<RefCell<Arc<AssetLibrary>>>,
    /// 当前生效的资产声明（命令行 + 场景 `assets` 段），热重载时按需重算。
    asset_specs: Rc<RefCell<Vec<AssetSpec>>>,
    /// 命令行 `--asset`（热重载重算资产声明时仍需带上）。
    cli_assets: Vec<PathBuf>,
    /// 命令行 `--font`（M1 文字渲染）：显式指定的文本字体，空表示用系统字体。
    cli_fonts: Vec<PathBuf>,
    /// `--assets-root`：场景内相对资产路径的解析根；`None` 时用场景文件所在目录。
    assets_root: Option<PathBuf>,
    /// 从资产 spawn 出来的节点（共享给场景重建回调，热重载时同步刷新）。
    asset_nodes: Rc<RefCell<Vec<NodeId>>>,
    /// `--run-seconds`：自动退出的秒数；`None` 表示一直运行。
    run_seconds: Option<f32>,
    /// 已运行的真实时长（秒），用于 `--run-seconds` 判定。
    run_elapsed: f32,
    /// 是否已打印过起始帧的动画/骨骼探针。
    probe_logged: bool,
    /// 起始帧的骨骼节点世界位置快照，用于在收尾时给出「动了多少」的数值。
    probe_snapshot: Vec<(String, Vec3)>,
    /// 蒙皮质心底账（名称 → 质心），与 `probe_snapshot` 同理用于算位移。
    probe_skin_snapshot: Vec<(String, Vec3)>,
    /// §18.7 一致性断言探针（M6）：每 [`r3e_core::ALIGN_SAMPLE_EVERY`] 帧比对一次
    /// 「实体世界坐标」与「蒙皮网格 AABB 中心世界坐标」的漂移，记账 + 峰值进 HUD。
    align_probe: AlignProbe,
    /// 最近一次 HUD 输出的帧号，用于周期性刷 HUD（不回放日志热循环）。
    align_hud_frame: u64,
    /// 请求在本次事件处理结束后退出事件循环。
    exit_pending: bool,
    /// 编辑器请求服务端；`--rpc-port` 未指定（或绑定失败）时为 `None`。
    ///
    /// 主循环只认 [`EditorService`] 端口：它不知道对面是 TCP + JSON-RPC，
    /// 也不知道协议版本——那两件事属于 `r3e-editor-host`，不属于运行时。
    editor: Option<Box<dyn EditorService>>,
    /// 固定步长（秒）：`Some` = headless / 测试模式，`None` = 按墙钟计时。
    ///
    /// 无窗口运行必须**可复现**：同一份场景 + 同一个脚本跑 600 帧，两次数值轨迹
    /// 要逐位相同，否则「无头跑通了」只是一句口号。墙钟 dt 做不到这一点。
    fixed_dt: Option<f32>,
    quality_capture: Option<crate::quality_capture::QualityCapture>,
    quality_error: Option<String>,
    quality_complete: bool,
    /// 每帧最多消化的编辑器请求数，避免编辑器洪泛把一帧拖成几百毫秒。
    rpc_max_per_frame: usize,
    /// `--window-size WxH`：窗口物理像素尺寸；`None` = 1280x720 逻辑尺寸。
    window_size: Option<(u32, u32)>,
    /// `--capture-frame <png>`：待落盘的截图路径（`None` = 本进程不产图）。
    capture_frame: Option<PathBuf>,
    /// `--capture-after <n>`：第几帧之后截图（已夹到 ≥1）。
    capture_after: u64,
    /// `--time-scale <x>`：模拟时间缩放（慢放/快放，作用于仿真 dt）。
    time_scale: f32,
    /// `--preview-stream` 的写端；`None` = 普通窗口运行（画面直接上屏）。
    preview: Option<preview_stream::PreviewStream>,
    /// `StepFrame` 场景命令登记的单帧步进请求（暂停状态下消费一次）。
    step_frame_pending: bool,
    /// 本帧是否已经截过图（一次进程只截一张，截完就退出）。
    capture_done: bool,
    /// 已上传到渲染器的反射探针配置（扩展二十三）。相等就不重传：
    /// HDR 解码 + 六面预滤波是几百毫秒级的一次性开销，逐帧重算等于自杀。
    applied_env_map: Option<r3e_core::envmap::EnvironmentMapSettings>,
    applied_ibl: Option<std::sync::Arc<envmap::AssetIbl>>,
    /// 上次**加载失败**的探针配置。用同一份配置再试只会再失败一次，
    /// 记在这里就能保证坏图只在切换时刷一条日志，而不是每帧一条。
    env_map_error: Option<r3e_core::envmap::EnvironmentMapSettings>,
    /// G4-P1：已应用的局部探针配置。等于场景当前值时不重做预滤波（昂贵）。
    applied_probes: Vec<r3e_core::envmap::SceneProbe>,
    /// 地形上 GPU 的接线器（M2-C03b）：装配与判重都在 `terrain_draw`。
    terrain_draw: TerrainDrawer,
    /// 声学探针调度与时间平滑状态（P7）：按声源 key 记录平滑结果与上次探测帧。
    acoustic_state: HashMap<String, AcousticSourceState>,
    /// 探针轮转游标（绑定表下标）与帧计数（LOD 间隔 / 分帧预算用）。
    acoustic_cursor: usize,
    acoustic_frame: u64,
    /// P9：声学能量可视化 sprite 缓存与最近重算帧号。
    acoustic_viz_sprites: Vec<r3e_render::ParticleSprite>,
    acoustic_viz_frame: u64,
    /// Phase 4：入水水花粒子（受网格求解场流场驱动）。
    fluid_spray: crate::fluid_spray::FluidSpray,
    /// Phase 5：流体示踪粒子（受合并流场拖曳，并给烟雾注入密度）。
    fluid_particles: crate::fluid_particles::FluidParticles,
    /// Phase 5：本帧构建的耦合场（更新阶段产出，渲染阶段交给 renderer）。
    pending_fluid_coupling: Option<r3e_core::FluidCouplingField>,
}

/// 单条声源的探针平滑状态（运行时私有）。
#[derive(Debug, Clone, Default)]
pub(crate) struct AcousticSourceState {
    pub(crate) smoothed: crate::acoustics::AcousticResult,
    pub(crate) last_probe_frame: Option<u64>,
}

impl EngineApp {}

/// 后台线程读取 stdin，把每一行送到主循环执行。
fn spawn_console() -> mpsc::Receiver<String> {
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("r3e-console".into())
        .spawn(move || {
            use std::io::BufRead;
            let stdin = std::io::stdin();
            for line in stdin.lock().lines() {
                match line {
                    Ok(l) => {
                        if tx.send(l).is_err() {
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
        })
        .ok();
    rx
}

/// 一条待导入的资产：路径 + 可选整体变换 + 是否 spawn 成物件。
///
/// 路径同时用作 `AssetId` 与 `asset:<路径>#<序号>` 引用键（`AssetId::from_path`
/// 内部会做小写与正斜杠归一化，因此两种写法指向同一资产）。
#[derive(Clone)]
pub(crate) struct AssetSpec {
    pub(crate) path: PathBuf,
    pub(crate) position: Option<[f32; 3]>,
    pub(crate) rotation: Option<[f32; 3]>,
    pub(crate) scale: Option<[f32; 3]>,
    pub(crate) spawn: bool,
    /// 场景 JSON `assets[].anim` 段（P3）：声明要播放的片段与参数。
    pub(crate) anim: Option<AnimDecl>,
}

/// 读一张 Radiance `.hdr`（RGBE）并解码成线性辐亮度图。相对路径按 `base_dir` 解析。
fn read_hdr_image(raw: &str, base_dir: &Path) -> Result<HdrImage, String> {
    let mut path = PathBuf::from(raw.trim());
    if path.is_relative() {
        path = base_dir.join(path);
    }
    let bytes = std::fs::read(&path).map_err(|e| format!("读取 {} 失败: {e}", path.display()))?;
    envmap::decode_radiance(&bytes)
        .ok_or_else(|| format!("{} 不是有效的 Radiance HDR（RGBE）", path.display()))
}

/// 把任意边长的面双线性重采样到 `size²`。
///
/// 六面 `.hdr` 各自尺寸不一致是很常见的手工制作产物（甚至同一套图在不同工具里
/// 导出尺寸不同），而 [`Cubemap::new`] 要求六面严格等边——这里主动统一，
/// 比让用户自己改图友好得多。
fn fit_face(image: &HdrImage, size: usize) -> HdrImage {
    if image.width() == size && image.height() == size {
        return image.clone();
    }
    let mut pixels = Vec::with_capacity(size * size);
    let inv = 1.0 / size as f32;
    for y in 0..size {
        let v = (y as f32 + 0.5) * inv;
        for x in 0..size {
            let u = (x as f32 + 0.5) * inv;
            let c = image.sample_uv(u, v);
            pixels.push([c.x, c.y, c.z]);
        }
    }
    HdrImage::new(size, size, pixels).unwrap_or_else(|| image.clone())
}

/// 按场景段加载并预滤波反射探针（扩展二十三）。
///
/// 纯 CPU：读文件 → 解码 RGBE → 统一面边长 → 预滤波 mip 链。GPU 上传在
/// [`r3e_render::Renderer::set_env_probe`] 里，本函数不认识 wgpu。
///
/// 失败一律返回可读的中文原因（哪一面、哪个路径、为什么），调用方据此退回解析 IBL；
/// 这里不做任何重试或兜底图替换——「静默用一张灰图顶替」会让用户以为探针生效了。
fn load_env_probe(
    settings: &EnvironmentMapSettings,
    base_dir: &Path,
) -> Result<envmap::PrefilteredEnv, String> {
    let face_size = settings.face_size;
    let base = if let Some(faces) = settings.faces.as_ref() {
        // `sanitized()` 已保证长度恰为 6；这里再断言一次只是为了把「绕过收敛直接调」
        // 的错误早点暴露出来
        if faces.len() != envmap::CUBE_FACES {
            return Err(format!(
                "六面图需要 {} 条路径，收到 {} 条",
                envmap::CUBE_FACES,
                faces.len()
            ));
        }
        let mut images = Vec::with_capacity(envmap::CUBE_FACES);
        for (index, raw) in faces.iter().enumerate() {
            let image = read_hdr_image(raw, base_dir)
                .map_err(|e| format!("面 {}（{raw}）: {e}", envmap::CUBE_FACE_NAMES[index]))?;
            images.push(fit_face(&image, face_size));
        }
        envmap::Cubemap::new(face_size, images)
            .ok_or_else(|| format!("六面图无法组成 {face_size}² 立方体"))?
    } else if let Some(raw) = settings.equirect.as_deref() {
        let image = read_hdr_image(raw, base_dir)?;
        envmap::equirect_to_cubemap(&image, face_size)
    } else {
        return Err("既没有 equirect 也没有 faces".to_string());
    };
    Ok(envmap::prefilter_specular(&base, settings.mip_levels))
}

/// 合并命令行 `--asset` 与场景文件 `assets` 段。
///
/// 命令行排在最前，便于临时替换 / 追加；场景内相对路径按 `assets_root` 解析，
/// 未指定 `--assets-root` 时退回场景文件所在目录（保持旧行为）。
pub(crate) fn collect_asset_specs(
    scene: &Scene,
    scene_path: &Path,
    assets_root: Option<&Path>,
    cli: &[PathBuf],
) -> Vec<AssetSpec> {
    let base_dir =
        assets_root.unwrap_or_else(|| scene_path.parent().unwrap_or_else(|| Path::new(".")));
    let mut specs: Vec<AssetSpec> = cli
        .iter()
        .map(|path| AssetSpec {
            path: path.clone(),
            position: None,
            rotation: None,
            scale: None,
            spawn: true,
            anim: None,
        })
        .collect();

    for decl in &scene.assets {
        let raw = decl.path.trim();
        if raw.is_empty() {
            log::warn!("场景 assets 段存在空 path，已跳过");
            continue;
        }
        let mut path = PathBuf::from(raw);
        if path.is_relative() {
            path = base_dir.join(path);
        }
        specs.push(AssetSpec {
            path,
            position: decl.position,
            rotation: decl.rotation,
            scale: decl.scale,
            spawn: decl.spawn.unwrap_or(true),
            anim: decl.anim.clone(),
        });
    }
    specs
}

/// 两条资产声明是否等价（用于热重载时判断要不要重新导入）。
///
/// 不实现 `PartialEq` 而是手写：`AnimDecl` 在 core 层没有派生，且语义上
/// 只需要「路径 + 变换 + spawn + 动画参数」这几项参与比较。
fn asset_spec_eq(a: &AssetSpec, b: &AssetSpec) -> bool {
    a.path == b.path
        && a.spawn == b.spawn
        && a.position == b.position
        && a.rotation == b.rotation
        && a.scale == b.scale
        && match (&a.anim, &b.anim) {
            (None, None) => true,
            (Some(x), Some(y)) => {
                x.clip == y.clip
                    && x.speed == y.speed
                    && x.looping == y.looping
                    && x.time == y.time
                    && x.play == y.play
            }
            _ => false,
        }
}

/// 取节点的 AIR 网格数据（资产优先、内置图元兜底），供物理推断碰撞体。
///
/// 与渲染层同一个 `MeshProvider` 语义：谁提供数据不重要，物理只认 `MeshData`。
pub(crate) fn node_mesh_data(assets: &AssetLibrary, mesh: MeshRef) -> Option<MeshData> {
    <AssetLibrary as MeshProvider>::mesh_data(assets, mesh)
        .or_else(|| r3e_core::procedural::ProceduralProvider::new().mesh_data(mesh))
}

/// 存档默认落点：与场景文件同目录、同名 + `.archive.json`。
///
/// 单独成一个函数是为了让 RPC 侧（`scene.archive.save` 省略 path 时）与主循环
/// 走同一条路径规则——两处各写一份是最容易长歪的地方。
pub fn default_archive_path(scene_path: &Path) -> PathBuf {
    scene_path.with_extension("archive.json")
}

/// 无窗口的「加载 → 规范化保存」：把场景读进内存再按引擎写法写回 `out`。
///
/// 给 CI / 脚本批量把手写的场景 JSON 规范成统一格式用（`--save-scene <out>`）。
/// 不应用命令行物理覆盖——保存的是**文件里声明的源数据**，不是进程运行期状态。
///
/// 返回 `(物件数, 写入字节数)`。
pub fn save_scene_file(scene_path: &Path, out: &Path) -> Result<(usize, u64), String> {
    let src = std::fs::read_to_string(scene_path)
        .map_err(|e| format!("读取场景 {} 失败: {e}", scene_path.display()))?;
    let scene = r3e_doc::parse_scene(&src).map_err(|e| format!("场景解析失败: {e}"))?;
    let nodes = scene.len();
    scene.save_to_path(out)?;
    let bytes = std::fs::metadata(out).map(|m| m.len()).unwrap_or(0);
    Ok((nodes, bytes))
}

/// P3 数值验收：打印每个片段的轨道统计，并在若干时刻采样「位移最大的轨道」。
///
/// 骨骼动画在 P4 之前不会改变网格形状（顶点是 P2 烘焙好的世界坐标），
/// 所以这里用采样表证明「轨道 → 节点 TRS」这条链路真的在动，而不是靠肉眼看窗口。
pub fn dump_anim(path: &Path, want_clip: Option<&str>) -> Result<String, String> {
    let mut library = AssetLibrary::new();
    let id = library
        .load(path)
        .map_err(|e| format!("资产导入失败: {e}"))?;
    let entry = library
        .get(id)
        .ok_or_else(|| format!("资产 {} 未在库中", path.display()))?;

    let mut out = String::new();
    out.push_str(&format!("动画报告 {}\n", path.display()));
    out.push_str(&format!(
        "节点 {} / 网格 {} / 动画栈 {}\n",
        entry.nodes.len(),
        entry.meshes.len(),
        entry.animations.len()
    ));
    if entry.animations.is_empty() {
        out.push_str("该资产没有动画栈（静态模型）\n");
        return Ok(out);
    }

    for (i, clip) in entry.animations.iter().enumerate() {
        if let Some(want) = want_clip.map(str::trim).filter(|s| !s.is_empty()) {
            if !clip.name.eq_ignore_ascii_case(want) {
                continue;
            }
        }
        let keys: usize = clip.tracks.iter().map(|t| t.keys.len()).sum();
        out.push_str(&format!(
            "\n[{i}] {:<12} 时长 {:>6.2}s  轨道 {:>3}  关键帧 {:>5}\n",
            clip.name,
            clip.duration,
            clip.tracks.len(),
            keys
        ));

        // 找出位置变化幅度最大的轨道，用它证明采样不是常量
        let mut best: Option<(&r3e_core::AnimTrack, f32)> = None;
        for track in &clip.tracks {
            let (Some(first), Some(last)) = (track.keys.first(), track.keys.last()) else {
                continue;
            };
            let span = (last.position - first.position).length()
                + (first.position - track.keys[track.keys.len() / 2].position).length();
            if best.map(|(_, s)| span > s).unwrap_or(true) {
                best = Some((track, span));
            }
        }
        let Some((track, span)) = best else {
            out.push_str("  （所有轨道都没有关键帧）\n");
            continue;
        };
        out.push_str(&format!(
            "  位移最大轨道: {}（幅度 {:.3}）\n",
            if track.node_path.is_empty() {
                format!("#{}", track.node_index)
            } else {
                track.node_path.clone()
            },
            span
        ));
        let duration = clip.duration.max(1e-4);
        for step in 0..5 {
            let t = duration * step as f32 / 4.0;
            if let Some(tr) = track.sample(t) {
                let e = tr.rotation.to_euler(glam::EulerRot::XYZ);
                out.push_str(&format!(
                    "    t={:.2}s  pos({:>8.2}, {:>8.2}, {:>8.2})  euler_deg({:>7.1}, {:>7.1}, {:>7.1})\n",
                    t,
                    tr.position.x,
                    tr.position.y,
                    tr.position.z,
                    e.0.to_degrees(),
                    e.1.to_degrees(),
                    e.2.to_degrees()
                ));
            }
        }
    }
    Ok(out)
}
#[cfg(test)]
#[path = "app/morph_bind_tests.rs"]
mod morph_bind_tests;

#[cfg(test)]
#[path = "app/key_event_tests.rs"]
mod key_event_tests;

#[cfg(test)]
#[path = "app/quality_capture_guard_tests.rs"]
mod quality_capture_guard_tests;

#[cfg(test)]
#[path = "app/combat_fx_e2e_tests.rs"]
mod combat_fx_e2e_tests;

#[path = "app_probes.rs"]
mod app_probes;

#[path = "app_scene.rs"]
mod app_scene;

#[path = "app_input.rs"]
mod app_input;

#[path = "app_capture.rs"]
mod app_capture;

#[path = "app_init.rs"]
mod app_init;

#[path = "app_frame.rs"]
mod app_frame;

#[path = "app_eventloop.rs"]
mod app_eventloop;

#[path = "app_touch.rs"]
mod app_touch;
