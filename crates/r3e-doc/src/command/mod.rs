//! 命令层 v0：把「改场景」变成可命名、可撤销的值。
//!
//! 一条命令 = 一个自包含的值对象（[`CommandKind`]），既知道怎么 `apply`，也知道怎么
//! `undo`。`undo` 靠的是**前像**：构造命令时从当前场景读出旧值一并带走，撤销就是把
//! 旧值写回去，不依赖任何全局快照。
//!
//! 与 `SceneCommand`（`r3e-core::scene_stack`）的分工：那是**整个场景**的存档/回放单元
//! （场景栈换档用），这里是**单个编辑动作**的粒度（编辑器撤销、脚本可审计、S4 差分哈希）。
//!
//! v0 落地 17 条，按域分组：
//!
//! | 域 | 命令 |
//! |---|---|
//! | 节点 | `SpawnNode` `DespawnNode` `SetTransform` `SetVisible` `SetNodeColor` `SetNodeMaterial` |
//! | 环境 | `SetCamera` `SetEnvironment` `SetPostFx` |
//! | 灯光 | `UpsertLocalLight` `RemoveLocalLight` |
//! | 地形 | `UpsertTerrainPatch` `RemoveTerrainPatch` |
//! | 材质 | `UpsertMaterial` `RemoveMaterial` `SetNodeMaterialRef` |
//! | UI / 文本 | `UpsertUi` `RemoveUi` `UpsertText` `RemoveText` |
//!
//! 未纳入（M1）：`RenameNode` / `SetAnim*` / `SetMorph*`。后三者要等命令面覆盖动画与
//! 形变域，见 `docs/已完成/M0S3_DOC_LAYER.md` §7 偏离登记。`DespawnNode` 已随 core 侧
//! [`r3e_core::Scene::capture_subtree`] / [`r3e_core::Scene::restore_subtree`] 补齐。

mod env;
mod material;
mod scene;
mod terrain;
mod ui;

use r3e_core::prefab::{ObjectOverride, PrefabTemplate};
use r3e_core::{
    Camera, CharacterSpec, EnvironmentSettings, LocalLight, NodeId, NodeSubtreeSnapshot,
    ObjectDesc, PostFxSettings, Scene, SceneMaterialDecl, ScreenText, SurfaceMaterial,
    TerrainPatch, Transform, UiElement, Vec4,
};

use crate::{DocError, Document, Mark, UndoGroup};

/// 可撤销命令。
///
/// 实现方只需给出 [`Command::kind`]，`apply` / `undo` 默认转交给值对象。
/// 自定义命令（上层想加自己的编辑动作）实现这个 trait 即可进 [`Document::apply`]，
/// 不需要改 `r3e-doc`。
pub trait Command {
    /// 命令的值形态（自带前像，可直接入撤销栈）。
    fn kind(&self) -> CommandKind;

    /// 执行。失败时不留下记账痕迹（见 [`Document::apply`]）。
    fn apply(&self, scene: &mut Scene) -> Result<(), DocError> {
        self.kind().apply(scene)
    }

    /// 撤销。
    fn undo(&self, scene: &mut Scene) -> Result<(), DocError> {
        self.kind().undo(scene)
    }

    /// 展示名（撤销栈 UI、日志）。
    fn label(&self) -> &'static str {
        self.kind().label()
    }
}

/// 命令值对象：新值 + 前像。
///
/// 前像在**构造时**从场景抓取，因此命令一旦造出来就与场景解耦：先造一批、稍后统一
/// 执行、失败再整体回滚，都是安全的。
/// 注意：`ObjectDesc` / `Camera` 在 core 里没有 `PartialEq`，所以这里不推导 `PartialEq`；
/// 命令相等性请按变体 + 前像字段自行比对（测试里用 `matches!`）。
#[derive(Debug, Clone)]
// 命令枚举是公开 API，Box 变体会改变外部 matches!/构造写法；大小差异是可接受的。
#[allow(clippy::large_enum_variant)]
pub enum CommandKind {
    /// 新建物件。撤销按名字删除（`spawn` 重名即失败，名字唯一，删除精确）。
    SpawnNode {
        /// 物件描述（撤销时用其中的 `name` 定位）。
        desc: ObjectDesc,
    },
    /// 删除物件（含子物件）。撤销靠整棵子树的删除前像原位插回。
    ///
    /// 为什么不能像其它命令那样只存「名字 + 几个字段」：`Node` 无法由公开接口再造，
    /// 而删除会连带剪掉 skins / morphs 绑定与 prefab 实例记录。前像必须把整棵子树
    /// 连同它在 `order` / 父 `children` 里的下标一起抓下来，见
    /// [`Scene::capture_subtree`] / [`Scene::restore_subtree`]。
    DespawnNode {
        /// 删除前像（根 + 所有后代 + 相关绑定）。
        snapshot: NodeSubtreeSnapshot,
    },
    /// 改节点变换。
    SetTransform {
        /// 目标节点。
        id: NodeId,
        /// 前像。
        old: Transform,
        /// 新值。
        new: Transform,
    },
    /// 改节点可见性。
    SetVisible {
        /// 目标节点。
        id: NodeId,
        /// 前像。
        old: bool,
        /// 新值。
        new: bool,
    },
    /// 改节点颜色（RGBA 线性）。
    SetNodeColor {
        /// 目标节点。
        id: NodeId,
        /// 前像。
        old: Vec4,
        /// 新值。
        new: Vec4,
    },
    /// 整体写物件材质；`None` = 清掉覆盖、回退到网格默认材质。
    SetNodeMaterial {
        /// 目标节点名。
        name: String,
        /// 前像。
        old: Option<SurfaceMaterial>,
        /// 新值。
        new: Option<SurfaceMaterial>,
    },
    /// 换摄像机。
    SetCamera {
        /// 前像。
        old: Camera,
        /// 新值。
        new: Camera,
    },
    /// 换环境探针（`None` = 回退常数环境光）。
    SetEnvironment {
        /// 前像。
        old: Option<EnvironmentSettings>,
        /// 新值。
        new: Option<EnvironmentSettings>,
    },
    /// 换 HDR 后处理参数。
    SetPostFx {
        /// 前像。
        old: Option<PostFxSettings>,
        /// 新值。
        new: Option<PostFxSettings>,
    },
    /// 按 key 写局部光源（同 key 覆盖）。
    UpsertLocalLight {
        /// 新光源。
        next: LocalLight,
        /// 前像；`None` 表示此前没有这盏灯，撤销即删除。
        old: Option<LocalLight>,
    },
    /// 按 key 删局部光源。
    RemoveLocalLight {
        /// 被删的光源（撤销即原样写回）。
        old: LocalLight,
    },
    /// 按 key 写 UI 元素。
    UpsertUi {
        /// 新元素。
        next: UiElement,
        /// 前像。
        old: Option<UiElement>,
    },
    /// 按 key 删 UI 元素。
    RemoveUi {
        /// 被删元素。
        old: UiElement,
    },
    /// 按 key 写屏幕文本。
    UpsertText {
        /// 新文本。
        next: ScreenText,
        /// 前像。
        old: Option<ScreenText>,
    },
    /// 按 key 删屏幕文本。
    RemoveText {
        /// 被删文本。
        old: ScreenText,
    },
    /// 按 name 写地形块（同名覆盖，M1-S3-C）。
    UpsertTerrainPatch {
        /// 新地形块。
        next: TerrainPatch,
        /// 前像；`None` 表示此前没有这块地形，撤销即删除。
        old: Option<TerrainPatch>,
    },
    /// 按 name 删地形块（M2-C06）。
    ///
    /// 为什么 M1 只有 `UpsertTerrainPatch` 也要补这条：`terrain.remove` 是一条独立
    /// 命令，「删」不能靠 upsert 表达（apply 只会写回同名块）。撤销要能把那一块**原样
    /// 写回**，所以前像必须整块存下来，而不是只存名字——地形块的高度样本改一个点
    /// 就是另一块地。
    RemoveTerrainPatch {
        /// 被删的地形块（撤销即原样写回）。
        old: TerrainPatch,
    },
    /// 按 name 写场景材质（同名覆盖，M1-S4-A）。
    UpsertMaterial {
        /// 新材质。
        next: SceneMaterialDecl,
        /// 前像；`None` 表示此前没有这份材质，撤销即删除。
        old: Option<SceneMaterialDecl>,
    },
    /// 按 name 删场景材质（M1-S4-A）。
    RemoveMaterial {
        /// 被删的材质（撤销即原样写回）。
        old: SceneMaterialDecl,
    },
    /// 改节点的场景材质引用（M1-S4-A）；`None` = 清除引用。
    SetNodeMaterialRef {
        /// 目标节点名。
        name: String,
        /// 前像（引用名本身，不是解析后的材质）。
        old: Option<String>,
        /// 新值。
        new: Option<String>,
    },
    /// 改节点的角色控制器配置（M2-B01）；`None` = 该节点不再是角色。
    ///
    /// `CharacterSpec` 只是**静态配置**，所以进撤销栈是安全的：运行态
    /// （位置 / 速度 / 是否着地）一律不进场景，否则「同一场景两次回放」
    /// 会因为角色走到哪儿而产生不同的 `state_hash`。
    SetNodeCharacter {
        /// 目标节点名。
        name: String,
        /// 前像。
        old: Option<CharacterSpec>,
        /// 新值。
        new: Option<CharacterSpec>,
    },
    /// 登记 / 替换一个 Prefab 模板（M2-E03）。
    ///
    /// 只动**模板表**，不碰场景里的节点与实例：实例化是 `SpawnNode` 的活儿。
    /// `old = None` 表示此前没有这个 ID（撤销即摘条目），`old = Some` 表示本次是
    /// 同 ID 替换（撤销把旧模板写回）；两者都只靠前像，不依赖快照。
    DefinePrefab {
        /// 新模板（`id` 决定落到表里哪一格）。
        next: PrefabTemplate,
        /// 前像；`None` = 本次是新增。
        old: Option<PrefabTemplate>,
    },
    /// 改某个 Prefab 实例相对模板的**整份**覆盖（M2-E03）。
    ///
    /// 粒度是整份覆盖而不是单字段：`ObjectOverride` 本身就是可序列化的值，
    /// 单字段操作（set / clear）在工具层拼好整份再下发即可；撤销时把前像整份写回，
    /// 天然可逆（判据⑫）。只改实例记录，不重算节点——覆盖落到节点上属运行态，
    /// 由 E04 的宿主管线负责。
    SetNodePrefabOverride {
        /// 实例名（= 节点名）。
        name: String,
        /// 前像（整份覆盖）。
        old: ObjectOverride,
        /// 新值（整份覆盖）。
        new: ObjectOverride,
    },
}

impl CommandKind {
    /// 展示名（中文短标签，撤销栈直接显示）。
    pub fn label(&self) -> &'static str {
        match self {
            Self::SpawnNode { .. } => "新建物件",
            Self::DespawnNode { .. } => "删除物件",
            Self::SetTransform { .. } => "移动/旋转/缩放",
            Self::SetVisible { .. } => "切换可见性",
            Self::SetNodeColor { .. } => "改颜色",
            Self::SetNodeMaterial { .. } => "改材质",
            Self::SetCamera { .. } => "改摄像机",
            Self::SetEnvironment { .. } => "改环境",
            Self::SetPostFx { .. } => "改后处理",
            Self::UpsertLocalLight { .. } => "写局部光",
            Self::RemoveLocalLight { .. } => "删局部光",
            Self::UpsertUi { .. } => "写 UI",
            Self::RemoveUi { .. } => "删 UI",
            Self::UpsertText { .. } => "写文本",
            Self::RemoveText { .. } => "删文本",
            Self::UpsertTerrainPatch { .. } => "写地形",
            Self::RemoveTerrainPatch { .. } => "删地形",
            Self::UpsertMaterial { .. } => "写材质",
            Self::RemoveMaterial { .. } => "删材质",
            Self::SetNodeMaterialRef { .. } => "改材质引用",
            Self::SetNodeCharacter { .. } => "改角色配置",
            Self::DefinePrefab { .. } => "登记模板",
            Self::SetNodePrefabOverride { .. } => "改实例覆盖",
        }
    }

    /// 执行：把 `new` 写进场景。
    pub fn apply(&self, s: &mut Scene) -> Result<(), DocError> {
        match self {
            Self::SpawnNode { desc } => scene::spawn(s, desc),
            Self::DespawnNode { snapshot } => scene::despawn_subtree(s, snapshot),
            Self::SetTransform { id, new, .. } => scene::write_transform(s, *id, *new),
            Self::SetVisible { id, new, .. } => scene::write_visible(s, *id, *new),
            Self::SetNodeColor { id, new, .. } => scene::write_color(s, *id, *new),
            Self::SetNodeMaterial { name, new, .. } => scene::write_material(s, name, new),
            Self::SetCamera { new, .. } => env::write_camera(s, new),
            Self::SetEnvironment { new, .. } => env::write_environment(s, new),
            Self::SetPostFx { new, .. } => env::write_postfx(s, new),
            Self::UpsertLocalLight { next, .. } => env::write_local_light(s, next),
            Self::RemoveLocalLight { old } => env::remove_local_light(s, &old.key),
            Self::UpsertUi { next, .. } => ui::write_ui(s, next),
            Self::RemoveUi { old } => ui::remove_ui(s, &old.key),
            Self::UpsertText { next, .. } => ui::write_text(s, next),
            Self::RemoveText { old } => ui::remove_text(s, &old.key),
            Self::UpsertTerrainPatch { next, .. } => terrain::write_patch(s, next),
            Self::RemoveTerrainPatch { old } => terrain::remove_patch(s, &old.name),
            Self::UpsertMaterial { next, .. } => material::write_material(s, next),
            Self::RemoveMaterial { old } => material::remove_material(s, &old.name),
            Self::SetNodeMaterialRef { name, new, .. } => {
                material::write_node_material_ref(s, name, new)
            }
            Self::SetNodeCharacter { name, new, .. } => scene::write_character(s, name, new),
            Self::DefinePrefab { next, .. } => define_prefab(s, next),
            Self::SetNodePrefabOverride { name, new, .. } => write_prefab_overrides(s, name, new),
        }
    }

    /// 撤销：把前像写回去。
    pub fn undo(&self, s: &mut Scene) -> Result<(), DocError> {
        match self {
            Self::SpawnNode { desc } => scene::despawn(s, &desc.name),
            Self::DespawnNode { snapshot } => scene::restore_subtree(s, snapshot),
            Self::SetTransform { id, old, .. } => scene::write_transform(s, *id, *old),
            Self::SetVisible { id, old, .. } => scene::write_visible(s, *id, *old),
            Self::SetNodeColor { id, old, .. } => scene::write_color(s, *id, *old),
            Self::SetNodeMaterial { name, old, .. } => scene::write_material(s, name, old),
            Self::SetCamera { old, .. } => env::write_camera(s, old),
            Self::SetEnvironment { old, .. } => env::write_environment(s, old),
            Self::SetPostFx { old, .. } => env::write_postfx(s, old),
            Self::UpsertLocalLight { next, old } => match old {
                Some(old) => env::write_local_light(s, old),
                None => env::remove_local_light(s, &next.key),
            },
            Self::RemoveLocalLight { old } => env::write_local_light(s, old),
            Self::UpsertUi { next, old } => match old {
                Some(old) => ui::write_ui(s, old),
                None => ui::remove_ui(s, &next.key),
            },
            Self::RemoveUi { old } => ui::write_ui(s, old),
            Self::UpsertText { next, old } => match old {
                Some(old) => ui::write_text(s, old),
                None => ui::remove_text(s, &next.key),
            },
            Self::RemoveText { old } => ui::write_text(s, old),
            Self::UpsertTerrainPatch { next, old } => match old {
                Some(old) => terrain::write_patch(s, old),
                None => terrain::remove_patch(s, &next.name),
            },
            Self::RemoveTerrainPatch { old } => terrain::write_patch(s, old),
            Self::UpsertMaterial { next, old } => match old {
                Some(old) => material::write_material(s, old),
                None => material::remove_material(s, &next.name),
            },
            Self::RemoveMaterial { old } => material::write_material(s, old),
            Self::SetNodeMaterialRef { name, old, .. } => {
                material::write_node_material_ref(s, name, old)
            }
            Self::SetNodeCharacter { name, old, .. } => scene::write_character(s, name, old),
            Self::DefinePrefab { next, old } => match old {
                Some(old) => define_prefab(s, old),
                // 此前没登记过：撤销就是摘掉条目（`next.id` 与 `old` 的 id 由构造方保证同格）。
                None => {
                    s.prefabs.remove(&next.id);
                    Ok(())
                }
            },
            Self::SetNodePrefabOverride { name, old, .. } => write_prefab_overrides(s, name, old),
        }
    }

    /// 命令触及的节点名（若按名字寻址），诊断与冲突检测用。
    pub fn target_name(&self) -> Option<&str> {
        match self {
            Self::SpawnNode { desc } => Some(&desc.name),
            Self::DespawnNode { snapshot } => snapshot.root_name(),
            Self::SetNodeMaterial { name, .. } => Some(name),
            Self::UpsertLocalLight { next, .. } => Some(&next.key),
            Self::RemoveLocalLight { old } => Some(&old.key),
            Self::UpsertUi { next, .. } => Some(&next.key),
            Self::RemoveUi { old } => Some(&old.key),
            Self::UpsertText { next, .. } => Some(&next.key),
            Self::RemoveText { old } => Some(&old.key),
            Self::UpsertTerrainPatch { next, .. } => Some(&next.name),
            Self::RemoveTerrainPatch { old } => Some(&old.name),
            Self::UpsertMaterial { next, .. } => Some(&next.name),
            Self::RemoveMaterial { old } => Some(&old.name),
            Self::SetNodeMaterialRef { name, .. } => Some(name),
            Self::SetNodePrefabOverride { name, .. } => Some(name),
            _ => None,
        }
    }
}

/// 写模板表（`DefinePrefab` 的 apply / undo 共用）。
///
/// 表满、ID 形状非法、`proto.name` 为空一律翻成 [`DocError::Rejected`]：
/// 这些是「目标位置不合法」，与 `NotFound`（找不到目标）分成两类，
/// 上层据变体决定提示还是重试。
fn define_prefab(s: &mut Scene, template: &PrefabTemplate) -> Result<(), DocError> {
    s.define_prefab(template.clone())
        .map(|_outcome| ())
        .map_err(|err| DocError::Rejected(err.to_string()))
}

/// 把实例的整份覆盖写回（`SetNodePrefabOverride` 的 apply / undo 共用）。
///
/// 只改**实例记录**（`Scene::instances`，场景文件里的真源），不重算节点：
/// 覆盖改动落到节点上是运行态，由 E04 的宿主管线负责。若这里顺手重算节点，
/// 同一个覆盖就会同时存在「实例记录」与「节点字段」两份可写副本，
/// 保存 / 回放的确定性立刻变成两套真相。
fn write_prefab_overrides(
    s: &mut Scene,
    name: &str,
    overrides: &ObjectOverride,
) -> Result<(), DocError> {
    let record = s
        .instances
        .iter_mut()
        .find(|instance| instance.name == name)
        .ok_or_else(|| DocError::NotFound(name.to_string()))?;
    record.overrides = overrides.clone();
    Ok(())
}

impl Command for CommandKind {
    fn kind(&self) -> CommandKind {
        self.clone()
    }

    fn apply(&self, scene: &mut Scene) -> Result<(), DocError> {
        CommandKind::apply(self, scene)
    }

    fn undo(&self, scene: &mut Scene) -> Result<(), DocError> {
        CommandKind::undo(self, scene)
    }

    fn label(&self) -> &'static str {
        CommandKind::label(self)
    }
}

impl Document {
    /// 执行命令：成功才记账（版本 +1、置脏、写次数 +1），失败连版本都不动。
    ///
    /// 失败不推进版本很重要：撤销栈与版本号必须严格同步，否则 S4 的差分哈希会漏掉
    /// 一次「尝试了但没改」的空转。
    pub fn apply(&mut self, cmd: &dyn Command) -> Result<(), DocError> {
        let kind = cmd.kind();
        kind.apply(&mut self.scene)?;
        self.touch();
        self.undo.push_single(kind);
        Ok(())
    }

    /// 撤销最近**一笔**历史。栈空返回 [`DocError::NothingToUndo`]。
    ///
    /// 「一笔」= 一次 `apply`（单命令）或一次事务 `commit`（n 条命令）。因此一次 undo
    /// 会把整笔事务原样退回去，而不是退一条。
    ///
    /// 失败时该笔里没撤掉的命令留在栈上（只有成功撤销才出栈），避免「撤销失败还丢了历史」。
    pub fn undo(&mut self) -> Result<(), DocError> {
        let mark = self
            .undo
            .last()
            .map(UndoGroup::mark)
            .ok_or(DocError::NothingToUndo)?;
        self.undo.rollback_to(mark, &mut self.scene)?;
        self.touch();
        Ok(())
    }

    /// 回滚到水位 `mark`：撤销该标记及之后的**所有笔**（逆序），返回撤销的命令条数。
    ///
    /// 事务用它做原子回退边界；上层也能用它做「退回某个快照点」。
    pub fn rollback_to(&mut self, mark: Mark) -> Result<usize, DocError> {
        let undone = self.undo.rollback_to(mark, &mut self.scene)?;
        if undone > 0 {
            self.invalidate_hash_cache();
            self.touch();
        }
        Ok(undone)
    }

    /// 撤销栈深度（**笔数**，不是命令条数）。
    pub fn undo_depth(&self) -> usize {
        self.undo.len()
    }

    /// 撤销栈里累计的命令条数（含事务内的 n 条）。
    pub fn undo_commands(&self) -> usize {
        self.undo.total_cmds()
    }

    /// 下一次事务的水位标记（`rollback_to` 的边界锚点）。
    pub fn undo_mark(&self) -> Mark {
        self.undo.next_mark()
    }

    /// 清空撤销栈（存盘 / 换文档后调用）。
    pub fn clear_undo(&mut self) {
        self.undo.clear();
    }

    /// 最近一条命令的展示名（没有则为 `None`）。
    pub fn undo_label(&self) -> Option<&'static str> {
        self.undo.last_label()
    }
}
