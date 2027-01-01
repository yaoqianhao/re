// ============================================================================
// r3e 场景流程脚本 —— 由 `r3e-opening` / `flow-editor` 从 `*.flow.json` 生成，勿手改。
//   流程源: assets/flows/<name>.flow.json    重新生成: r3e-opening build
//
// 这是一份通用解释器：节点表（flow.nodes）与视频清单（flow.videos）由生成器注入，
// 支持五类节点：
//   video    商标视频：图集逐帧切 uv + 音轨，播完 / 跳过 → next
//   image    整图淡入停留淡出 → next
//   menu     菜单：goto 跳节点（场景节点则 scene_switch）/ toggle_sound 开关音量
//   scene    切进引擎场景：默认不显示任何悬浮 UI，Esc / 手柄 Start / 返回键唤出暂停菜单
//            （唤出时 set_world_paused(true) 暂停场景世界，再按一次继续游戏），菜单里可返回 / 切下一场景
//   settings 设置页：按「显示 / 音效 / 控制」三分类展示，逐行切换分辨率 / 后处理 /
//            音效开关 / 主音量 / 音效模式（标准/双声道/环绕声/高保真/重低音）/
//            手柄布局 / 键鼠动作绑定（回车或点击进入录制，按任意键或鼠标键完成绑定），
//            即时应用并写入会话设置，进入游戏场景后由 on_start 重新应用
//
// Rhai 约束（实测）：
//   - 辅助函数看不到顶层 let / const，所以辅助函数只收参数、只调引擎 API；
//     运行态（flow / node_id / node_t / scene_id / sound_on）只在 on_start / on_update 里读写。
//   - else-if 链与深层嵌套会触发「Expression exceeds maximum complexity」，
//     所以分支一律写成并列 if + 提前 return，嵌套逻辑拆成小函数。
// ============================================================================

const FLOW_SCENE = "flow_opening";
const FLOW_SCENE_PATH = "assets/flows/opening.scene.json";

fn flow_def() {
    let order = [];
    order.push("logo");
    order.push("warning");
    order.push("menu");
    order.push("settings");
    order.push("game");
    let nodes = #{};
    nodes["logo"] = #{ "kind": "video", "label": "商标视频", "next": "warning", "video": "rustlogovideo", "fade_in": 0.35, "fade_out": 0.45, "volume": 0.9 };
    nodes["warning"] = #{ "kind": "image", "label": "健康游戏忠告", "next": "menu", "image": "assets/logo/warn.png", "duration": 4.0, "fade_in": 0.35, "fade_out": 0.35 };
    nodes["menu"] = #{ "kind": "menu", "label": "主菜单", "background": "assets/logo/rust.webp", "hint": "点击按钮或按回车开始游戏", "items": [#{ "label": "开始游戏", "action": "goto", "target": "game", "alt_label": "" }, #{ "label": "设置", "action": "goto", "target": "settings", "alt_label": "" }, #{ "label": "重播开场", "action": "goto", "target": "logo", "alt_label": "" }] };
    nodes["settings"] = #{ "kind": "settings", "label": "设置", "background": "assets/logo/rust.webp", "title": "设置", "hint": "Tab 切换分类 · ↑↓ 选择 · ←→ 调整 · 回车绑定键位 · 退格返回 · 更改即时生效", "back": "menu", "back_label": "返回主菜单", "options": [#{ "key": "resolution", "label": "分辨率", "choices": ["1280x720", "1600x900", "1920x1080", "2560x1440", "960x540"] }, #{ "key": "tonemap", "label": "色调映射", "choices": ["none", "reinhard", "aces"] }, #{ "key": "bloom", "label": "泛光", "choices": ["off", "on"] }, #{ "key": "fxaa", "label": "抗锯齿 FXAA", "choices": ["off", "on"] }, #{ "key": "ssao", "label": "环境光遮蔽 SSAO", "choices": ["off", "on"] }, #{ "key": "exposure", "label": "曝光 EV", "choices": ["0.0", "0.5", "1.0", "1.5"] }, #{ "key": "sound", "label": "音效开关", "choices": ["on", "off"] }, #{ "key": "volume", "label": "主音量", "choices": ["100", "80", "60", "40", "20"] }, #{ "key": "audio_profile", "label": "音效模式", "choices": ["standard", "stereo", "surround", "hifi", "bass"] }, #{ "key": "bgm_volume", "label": "音乐音量", "choices": ["100", "80", "60", "40", "20", "0"] }, #{ "key": "sfx_volume", "label": "音效音量", "choices": ["100", "80", "60", "40", "20", "0"] }, #{ "key": "ui_volume", "label": "界面音量", "choices": ["100", "80", "60", "40", "20", "0"] }, #{ "key": "audio_test", "label": "试听音效", "choices": ["play"] }, #{ "key": "spatial", "label": "空间音频", "choices": ["on", "off"] }, #{ "key": "hrtf", "label": "HRTF 数据集", "choices": ["builtin", "demo"] }, #{ "key": "reflection", "label": "反射强度", "choices": ["100", "80", "60", "40", "20", "0"] }, #{ "key": "probe", "label": "声学探针", "choices": ["on", "off"] }, #{ "key": "energy_viz", "label": "能量可视化", "choices": ["on", "off"] }, #{ "key": "pad_layout", "label": "手柄布局", "choices": ["xbox", "playstation", "nintendo"] }, #{ "key": "bind.confirm", "label": "确认键", "choices": [] }, #{ "key": "bind.back", "label": "返回键", "choices": [] }, #{ "key": "bind.up", "label": "上移键", "choices": [] }, #{ "key": "bind.down", "label": "下移键", "choices": [] }, #{ "key": "bind.left", "label": "左移键", "choices": [] }, #{ "key": "bind.right", "label": "右移键", "choices": [] }] };
    nodes["game"] = #{ "kind": "scene", "label": "游戏场景", "scene": "assets/scene.json", "marker": "r3e-tech-demo", "title": "游戏暂停", "hint": "Esc / Start 继续游戏 · ↑↓ 选择 · 回车确认", "back": "menu", "back_label": "返回主菜单", "next": "", "next_label": "" };
    let videos = #{};
    videos["rustlogovideo"] = #{ "atlas": "assets/flows/media/rustlogovideo_atlas.jpg", "audio": "assets/flows/media/rustlogovideo_audio.wav", "fps": 24.0, "frames": 121, "cols": 11, "rows": 11, "duration": 5.05 };
    #{ "name": "opening", "title": "R3E", "subtitle": "RUST 3D ENGINE", "entry": "logo", "scene": "flow_opening", "scene_path": "assets/flows/opening.scene.json", "order": order, "nodes": nodes, "videos": videos }
}


const CLICK_SFX = "assets/audio/blip.wav";

// 运行态（顶层 let 可被 on_start / on_update 直接读写）
let flow = flow_def();
let node_id = "";
let node_t = 0.0;
let scene_id = "";
let sound_on = true;
let sw = 0.0;
let sh = 0.0;
// 菜单键盘选中项（↑↓ 切换，回车激活当前项）。
let menu_sel = 0;
let menu_node = "";
// 设置页：当前选中行 / 各行当前取值下标 / 已初始化的节点 id / 当前分类 / 正在录制的绑定动作。
let opt_sel = 0;
let opt_vals = [];
let opt_node = "";
let opt_cat = 0;
let bind_capture = "";
// 场景节点的暂停菜单：默认关闭；Esc / 手柄 Start / 返回键唤出并暂停场景世界。
let pause_open = false;
let pause_sel = 0;
// P8：声学材质推导表（新手引导弹窗）——进入场景默认弹出，G / 回车关闭，G 可重开。
let academy_open = true;

// ---------------------------------------------------------------- 纯函数

fn clamp01(v) {
    if v < 0.0 { return 0.0; }
    if v > 1.0 { return 1.0; }
    v
}

fn fade_in(t, dur) {
    if dur <= 0.0 { return 1.0; }
    clamp01(t / dur)
}

fn fade_out(t, total, dur) {
    if dur <= 0.0 { return 1.0; }
    clamp01((total - t) / dur)
}

// 16:9 素材在任意窗口里的等比适配尺寸（scale 叠在适配尺寸之上）。
fn fit_dim(sw, sh, scale) {
    let aspect = 1.7777778;
    let w = sw;
    let h = sh;
    if sw / sh > aspect {
        w = sh * aspect;
    }
    if sw / sh <= aspect {
        h = sw / aspect;
    }
    [w * scale, h * scale]
}

fn px(v) {
    v.to_string() + "px"
}

// 图集帧号 → [u0, v0, u1, v1]（行优先）。
fn frame_uv(f, cols, frames) {
    let idx = f;
    if idx < 0.0 { idx = 0.0; }
    if idx > frames - 1.0 { idx = frames - 1.0; }
    let col = (idx % cols).floor();
    let row = ((idx - col) / cols).floor();
    [col / cols, row / cols, (col + 1.0) / cols, (row + 1.0) / cols]
}

// 布局缩放：以 720p 为设计基准。
fn layout_scale(sh) {
    let k = sh / 720.0;
    if k < 0.55 { return 0.55; }
    if k > 1.6 { return 1.6; }
    k
}

// 跳过：任意键 / 鼠标左键 / 手柄 A 或 Start。
fn skip_pressed() {
    key_any_pressed() || mouse_pressed("left") || pad_pressed("a") || pad_pressed("start")
}

// 按钮交互态：矩形与边框两层都算命中（边框层级更高，实际命中的常是边框）。
fn btn_hover(rect_key, frame_key) {
    ui_hovered(rect_key) || ui_hovered(frame_key)
}

fn btn_click(rect_key, frame_key) {
    ui_clicked(rect_key) || ui_clicked(frame_key)
}

// 引擎的 text_set_align 只在折行块内偏移（单行文本等于左对齐），所以居中 / 右对齐
// 一律按实测宽度自己算 x：先 text_set_size 再量宽，最后 text_set_pos。
fn center_x(sw, key, size) {
    sw * 0.5 - text_width(text_content(key), size) * 0.5
}

fn right_x(sw, margin, key, size) {
    sw - margin - text_width(text_content(key), size)
}

fn style_button(rect_key, frame_key, label_key, hovered) {
    if hovered {
        ui_set_color(rect_key, 0.50, 0.10, 0.02, 0.96);
        ui_set_color(frame_key, 1.0, 0.68, 0.30, 1.0);
        text_set_color(label_key, 1.0, 0.93, 0.80);
        return;
    }
    ui_set_color(rect_key, 0.020, 0.018, 0.024, 0.90);
    ui_set_color(frame_key, 0.42, 0.24, 0.11, 0.95);
    text_set_color(label_key, 0.76, 0.80, 0.86);
}

// ---------------------------------------------------------------- 设置页分类 / 展示辅助

// 设置项归类：0 = 显示，1 = 音效，2 = 控制（手柄布局与键鼠动作绑定）。
fn option_cat(key) {
    if key == "sound" || key == "volume" || key == "audio_profile" {
        return 1;
    }
    if key == "bgm_volume" || key == "sfx_volume" || key == "ui_volume" || key == "audio_test" {
        return 1;
    }
    if key == "spatial" || key == "hrtf" || key == "reflection" || key == "probe" || key == "energy_viz" {
        return 1;
    }
    if key == "pad_layout" || key == "bind.confirm" || key == "bind.back" {
        return 2;
    }
    if key == "bind.up" || key == "bind.down" || key == "bind.left" || key == "bind.right" {
        return 2;
    }
    0
}

// 是否是键位绑定行（bind.<动作>）：候选值由运行时录入，不走固定候选循环。
fn is_bind_key(key) {
    if key == "bind.confirm" { return true; }
    if key == "bind.back" { return true; }
    if key == "bind.up" { return true; }
    if key == "bind.down" { return true; }
    if key == "bind.left" { return true; }
    if key == "bind.right" { return true; }
    false
}

fn bind_action_of(key) {
    if key == "bind.confirm" { return "confirm"; }
    if key == "bind.back" { return "back"; }
    if key == "bind.up" { return "up"; }
    if key == "bind.down" { return "down"; }
    if key == "bind.left" { return "left"; }
    if key == "bind.right" { return "right"; }
    ""
}

// 当前分类下可见的选项下标（按 n.options 原顺序）。
fn visible_options(opts, cat) {
    let out = [];
    for i in 0..opts.len() {
        if option_cat(opts[i].key) == cat {
            out.push(i);
        }
    }
    out
}

// 规范输入名 → 设置页展示文案。
fn key_label(name) {
    if name == "" { return "未绑定"; }
    if name == "enter" { return "回车 Enter"; }
    if name == "escape" { return "Esc"; }
    if name == "backspace" { return "退格 Backspace"; }
    if name == "space" { return "空格 Space"; }
    if name == "tab" { return "Tab"; }
    if name == "up" { return "↑"; }
    if name == "down" { return "↓"; }
    if name == "left" { return "←"; }
    if name == "right" { return "→"; }
    if name == "mouse_left" { return "鼠标左键"; }
    if name == "mouse_right" { return "鼠标右键"; }
    if name == "mouse_middle" { return "鼠标中键"; }
    if name == "mouse_back" { return "鼠标侧键1"; }
    if name == "mouse_forward" { return "鼠标侧键2"; }
    name.to_upper()
}

// 选项取值 → 设置页展示文案（内部值仍是英文规范名）。
fn option_display(key, value) {
    if key == "sound" {
        if value == "on" { return "开"; }
        return "关";
    }
    if key == "spatial" {
        if value == "on" { return "开"; }
        return "关";
    }
    if key == "hrtf" {
        if value == "demo" { return "演示数据集"; }
        return "内置合成";
    }
    if key == "reflection" {
        return value + "%";
    }
    if key == "probe" {
        if value == "on" { return "开"; }
        return "关";
    }
    if key == "energy_viz" {
        if value == "on" { return "开"; }
        return "关";
    }
    if key == "volume" || key == "bgm_volume" || key == "sfx_volume" || key == "ui_volume" {
        return value + "%";
    }
    if key == "audio_test" {
        return "播放";
    }
    if key == "audio_profile" {
        if value == "standard" { return "标准"; }
        if value == "stereo" { return "双声道"; }
        if value == "surround" { return "环绕声"; }
        if value == "hifi" { return "高保真"; }
        if value == "bass" { return "重低音"; }
        return value;
    }
    if key == "tonemap" {
        if value == "none" { return "关闭"; }
        if value == "reinhard" { return "Reinhard"; }
        if value == "aces" { return "ACES"; }
        return value;
    }
    if key == "bloom" {
        if value == "on" { return "开"; }
        return "关";
    }
    if key == "fxaa" {
        if value == "on" { return "开"; }
        return "关";
    }
    if key == "ssao" {
        if value == "on" { return "开"; }
        return "关";
    }
    if key == "pad_layout" {
        if value == "xbox" { return "Xbox"; }
        if value == "playstation" { return "PlayStation"; }
        if value == "nintendo" { return "Nintendo"; }
        return value;
    }
    value
}

// 循环切换取值下标：step = ±1 正常移动，2（确认键）按 +1 处理。
fn cycle_index(idx, step, len) {
    let move_by = step;
    if move_by == 2 {
        move_by = 1;
    }
    (idx + move_by + len) % len
}

fn log_setting(key, value) {
    log("[flow] action=setting key=" + key + " value=" + value);
}

// 一行的交互步进：-1 / +1 切换取值（或进入绑定录制），2 = 确认键（普通行按 +1，绑定行进入录制）。
fn row_step(oi, r, cur_sel, delta, confirm, cur_cap) {
    if cur_cap != "" {
        return 0;
    }
    let s = oi.to_string();
    if btn_click("flow_optl_" + s, "flow_optlf_" + s) {
        return -1;
    }
    if btn_click("flow_optr_" + s, "flow_optrf_" + s) {
        return 1;
    }
    if r == cur_sel && delta != 0 {
        return delta;
    }
    if r == cur_sel && confirm {
        return 2;
    }
    0
}

// 处理一行设置项的样式 / 文案 / 交互，返回 [新录制动作, 新取值下标]。
fn handle_setting_row(o, oi, r, cur_sel, step, cur_cap, vals, click_sfx) {
    let s = oi.to_string();
    let lk = "flow_optl_" + s;
    let lf = "flow_optlf_" + s;
    let rk = "flow_optr_" + s;
    let rf = "flow_optrf_" + s;
    let ak = "flow_opta_" + s;
    let bk = "flow_optb_" + s;
    let nk = "flow_optn_" + s;
    let vk = "flow_optv_" + s;
    style_button(lk, lf, ak, btn_hover(lk, lf));
    style_button(rk, rf, bk, btn_hover(rk, rf));
    if r == cur_sel {
        text_set_color(nk, 1.0, 0.82, 0.50);
    }
    if r != cur_sel {
        text_set_color(nk, 0.72, 0.76, 0.84);
    }
    let new_cap = cur_cap;
    let new_idx = vals[oi];
    if is_bind_key(o.key) {
        let action = bind_action_of(o.key);
        let shown = "按键：" + key_label(bind_get(action));
        if cur_cap == action {
            shown = "按任意键…（Esc 取消）";
        }
        text_set(vk, shown);
        if step != 0 {
            new_cap = action;
            audio_play_bus("flow_click", click_sfx, 0.8, false, "ui");
            log("[flow] action=bind_wait key=" + o.key);
        }
    }
    if !is_bind_key(o.key) {
        if step != 0 {
            let len = o.choices.len();
            new_idx = cycle_index(new_idx, step, len);
            let value = o.choices[new_idx];
            apply_option(o.key, value, click_sfx);
            log_setting(o.key, value);
        }
        text_set(vk, option_display(o.key, o.choices[new_idx]));
    }
    [new_cap, new_idx]
}

// 音量百分比字符串 → 0..1 总音量。
fn volume_of(text) {
    if text == "100" { return 1.0; }
    if text == "80" { return 0.8; }
    if text == "60" { return 0.6; }
    if text == "40" { return 0.4; }
    if text == "20" { return 0.2; }
    if text == "0" { return 0.0; }
    0.8
}

// 0..1 增益 → 最接近的档位字符串（用于把引擎已加载的持久化配置回填到设置页）。
fn percent_label(gain) {
    if gain >= 0.9 { return "100"; }
    if gain >= 0.7 { return "80"; }
    if gain >= 0.5 { return "60"; }
    if gain >= 0.3 { return "40"; }
    if gain >= 0.1 { return "20"; }
    "0"
}

// 写一条键位绑定；若该输入已被别的动作占用，则两动作互换（避免一键触发两个动作）。
fn assign_binding(action, input_name) {
    let old = bind_get(action);
    let acts = ["confirm", "back", "up", "down", "left", "right"];
    for a in acts {
        if a != action {
            if bind_get(a) == input_name {
                bind_set(a, old);
                settings_set("bind." + a, old);
            }
        }
    }
    bind_set(action, input_name);
    settings_set("bind." + action, input_name);
}

// 录制键位每帧轮询：返回 [新 capture, 事件文案]（没有按键时文案为空串）。
fn poll_bind_capture(action) {
    let got = input_capture();
    if got == "" {
        return [action, ""];
    }
    if got == "escape" {
        return ["", "cancel"];
    }
    assign_binding(action, got);
    ["", "bind." + action + "=" + got]
}

fn style_tab(t, active) {
    let s = t.to_string();
    let rk = "flow_tab_" + s;
    let fk = "flow_tabf_" + s;
    let tk = "flow_tabt_" + s;
    if active {
        ui_set_color(rk, 0.30, 0.12, 0.03, 0.96);
        ui_set_color(fk, 1.0, 0.68, 0.30, 1.0);
        text_set_color(tk, 1.0, 0.93, 0.80);
        return;
    }
    ui_set_color(rk, 0.020, 0.018, 0.024, 0.88);
    ui_set_color(fk, 0.42, 0.24, 0.11, 0.95);
    text_set_color(tk, 0.72, 0.76, 0.84);
}

// 场景层名（= 场景 JSON 的 name）→ 流程里的 scene 节点 id。
fn scene_node_for_scene(flow, text) {
    for id in flow.order {
        let n = flow.nodes[id];
        if n.kind == "scene" && text.contains(n.marker) {
            return id;
        }
    }
    ""
}

// ---------------------------------------------------------------- 画面搭建

// 所有素材一开始就以 alpha=0 挂上：UI 通道按路径懒加载纹理，先挂上就能在
// 第一段播放期间把后面几张大图解码 / 上传完，切节点不卡顿。
fn preload_images(flow) {
    for id in flow.order {
        let n = flow.nodes[id];
        let k = n.kind;
        if k == "image" {
            ui_image("pre_img_" + id, "center", "0px", "0px", "100%", "100%", n.image, 1.0, 1.0, 1.0, 0.0);
        }
        if k == "menu" {
            ui_image("pre_bg_" + id, "center", "0px", "0px", "100%", "100%", n.background, 1.0, 1.0, 1.0, 0.0);
        }
        if k == "settings" {
            ui_image("pre_sbg_" + id, "center", "0px", "0px", "100%", "100%", n.background, 1.0, 1.0, 1.0, 0.0);
        }
        if k == "video" {
            let v = flow.videos[n.video];
            ui_image("pre_v_" + id, "center", "0px", "0px", "100%", "100%", v.atlas, 1.0, 1.0, 1.0, 0.0);
        }
    }
}

fn build_flow_ui(flow) {
    ui_rect("flow_bg", "center", "0px", "0px", "100%", "100%", 0.0, 0.0, 0.0, 1.0);
    ui_set_layer("flow_bg", 0);
    // 引擎颜色按线性空间混色，下面的数值是线性值。
    text_add("flow_t_skip", "按任意键跳过", 0.0, 0.0, 16.0, 0.06, 0.06, 0.08);
    text_set_alpha("flow_t_skip", 0.0);
    text_add("flow_t_menu_title", flow.title, 0.0, 0.0, 104.0, 1.0, 0.57, 0.16);
    text_set_alpha("flow_t_menu_title", 0.0);
    text_add("flow_t_menu_sub", flow.subtitle, 0.0, 0.0, 24.0, 0.80, 0.84, 0.90);
    text_set_alpha("flow_t_menu_sub", 0.0);
    text_add("flow_t_menu_hint", "", 0.0, 0.0, 16.0, 0.42, 0.46, 0.52);
    text_set_alpha("flow_t_menu_hint", 0.0);
    text_add("flow_t_set_title", "设置", 0.0, 0.0, 64.0, 1.0, 0.62, 0.24);
    text_set_alpha("flow_t_set_title", 0.0);
    text_add("flow_t_set_hint", "", 0.0, 0.0, 16.0, 0.42, 0.46, 0.52);
    text_set_alpha("flow_t_set_hint", 0.0);
    preload_images(flow);
}

fn build_menu_ui(background, hint, items) {
    ui_image("flow_menu_bg", "center", "0px", "0px", "100%", "100%", background, 1.0, 1.0, 1.0, 0.30);
    ui_set_layer("flow_menu_bg", 1);
    ui_rect("flow_menu_dim", "center", "0px", "0px", "100%", "100%", 0.0, 0.0, 0.0, 0.42);
    ui_set_layer("flow_menu_dim", 3);
    for i in 0..items.len() {
        let s = i.to_string();
        let rk = "flow_btn_" + s;
        let fk = "flow_btnf_" + s;
        ui_rect(rk, "center", "0px", "0px", "380px", "62px", 0.020, 0.018, 0.024, 0.90);
        ui_border(fk, "center", "0px", "0px", "380px", "62px", 2.0, 0.42, 0.24, 0.11, 0.95);
        ui_set_layer(rk, 5);
        ui_set_layer(fk, 6);
        text_add("flow_btnt_" + s, items[i].label, 0.0, 0.0, 28.0, 0.76, 0.80, 0.86);
    }
    text_set("flow_t_menu_hint", hint);
}

// 设置页静态骨架：背景 + 压暗层 + 分类页签 + 每行左右箭头按钮与标签/值文本 + 返回按钮。
fn build_settings_ui(n) {
    ui_image("flow_set_bg", "center", "0px", "0px", "100%", "100%", n.background, 1.0, 1.0, 1.0, 0.30);
    ui_set_layer("flow_set_bg", 1);
    ui_rect("flow_set_dim", "center", "0px", "0px", "100%", "100%", 0.0, 0.0, 0.0, 0.52);
    ui_set_layer("flow_set_dim", 3);
    text_set("flow_t_set_title", n.title);
    text_set("flow_t_set_hint", n.hint);
    // 分类页签：显示 / 音效 / 控制
    let tabs = ["显示", "音效", "控制"];
    for t in 0..3 {
        let s = t.to_string();
        let rk = "flow_tab_" + s;
        let fk = "flow_tabf_" + s;
        ui_rect(rk, "center", "0px", "0px", "150px", "44px", 0.020, 0.018, 0.024, 0.88);
        ui_border(fk, "center", "0px", "0px", "150px", "44px", 2.0, 0.42, 0.24, 0.11, 0.95);
        ui_set_layer(rk, 5);
        ui_set_layer(fk, 6);
        text_add("flow_tabt_" + s, tabs[t], 0.0, 0.0, 22.0, 0.76, 0.80, 0.86);
    }
    let opts = n.options;
    for i in 0..opts.len() {
        let s = i.to_string();
        let lk = "flow_optl_" + s;
        let lf = "flow_optlf_" + s;
        let rk = "flow_optr_" + s;
        let rf = "flow_optrf_" + s;
        ui_rect(lk, "center", "0px", "0px", "44px", "44px", 0.020, 0.018, 0.024, 0.90);
        ui_border(lf, "center", "0px", "0px", "44px", "44px", 2.0, 0.42, 0.24, 0.11, 0.95);
        ui_rect(rk, "center", "0px", "0px", "44px", "44px", 0.020, 0.018, 0.024, 0.90);
        ui_border(rf, "center", "0px", "0px", "44px", "44px", 2.0, 0.42, 0.24, 0.11, 0.95);
        ui_set_layer(lk, 5);
        ui_set_layer(lf, 6);
        ui_set_layer(rk, 5);
        ui_set_layer(rf, 6);
        text_add("flow_opta_" + s, "<", 0.0, 0.0, 24.0, 0.76, 0.80, 0.86);
        text_add("flow_optb_" + s, ">", 0.0, 0.0, 24.0, 0.76, 0.80, 0.86);
        text_add("flow_optn_" + s, opts[i].label, 0.0, 0.0, 26.0, 0.80, 0.84, 0.90);
        let initv = "";
        if opts[i].choices.len() > 0 {
            initv = opts[i].choices[0];
        }
        text_add("flow_optv_" + s, initv, 0.0, 0.0, 26.0, 1.0, 0.72, 0.36);
    }
    ui_rect("flow_sbtn_0", "center", "0px", "0px", "220px", "58px", 0.020, 0.018, 0.024, 0.90);
    ui_border("flow_sbtnf_0", "center", "0px", "0px", "220px", "58px", 2.0, 0.42, 0.24, 0.11, 0.95);
    ui_set_layer("flow_sbtn_0", 5);
    ui_set_layer("flow_sbtnf_0", 6);
    text_add("flow_sbtnt_0", n.back_label, 0.0, 0.0, 26.0, 0.76, 0.80, 0.86);
}

fn clear_dynamic() {
    audio_stop("flow_audio");
    for i in 0..12 {
        let s = i.to_string();
        ui_remove("flow_btn_" + s);
        ui_remove("flow_btnf_" + s);
        text_remove("flow_btnt_" + s);
    }
    for i in 0..25 {
        let s = i.to_string();
        ui_remove("flow_optl_" + s);
        ui_remove("flow_optlf_" + s);
        ui_remove("flow_optr_" + s);
        ui_remove("flow_optrf_" + s);
        text_remove("flow_opta_" + s);
        text_remove("flow_optb_" + s);
        text_remove("flow_optn_" + s);
        text_remove("flow_optv_" + s);
    }
    for t in 0..3 {
        let s = t.to_string();
        ui_remove("flow_tab_" + s);
        ui_remove("flow_tabf_" + s);
        text_remove("flow_tabt_" + s);
    }
    ui_remove("flow_set_bg");
    ui_remove("flow_set_dim");
    ui_remove("flow_menu_bg");
    ui_remove("flow_menu_dim");
    ui_remove("flow_pause_dim");
    ui_remove("flow_sbtn_0");
    ui_remove("flow_sbtnf_0");
    ui_remove("flow_sbtn_1");
    ui_remove("flow_sbtnf_1");
    text_remove("flow_stitle");
    text_remove("flow_shint");
    text_remove("flow_sbtnt_0");
    text_remove("flow_sbtnt_1");
    text_remove("flow_audio_hud");
    text_remove("flow_audio_hint");
    ui_remove("flow_ac_dim");
    ui_remove("flow_ac_panel");
    ui_remove("flow_ac_panel_b");
    text_remove("flow_ac_title");
    text_remove("flow_ac_body");
    text_remove("flow_ac_hint");
    audio_stop("audio_left");
    audio_stop("audio_right");
    audio_stop("audio_back");
    audio_stop("audio_ghost");
    ui_set_alpha("flow_video", 0.0);
    ui_set_alpha("flow_image", 0.0);
    text_set_alpha("flow_t_skip", 0.0);
    text_set_alpha("flow_t_menu_title", 0.0);
    text_set_alpha("flow_t_menu_sub", 0.0);
    text_set_alpha("flow_t_menu_hint", 0.0);
    text_set_alpha("flow_t_set_title", 0.0);
    text_set_alpha("flow_t_set_hint", 0.0);
}

// 进入某个流程节点：清掉上一节点的动态 UI，按类型挂上画面元素（视频节点顺带播音）。
fn setup_node_visuals(flow, id) {
    clear_dynamic();
    let n = flow.nodes[id];
    let k = n.kind;
    if k == "video" {
        let v = flow.videos[n.video];
        ui_image("flow_video", "center", "0px", "0px", "100%", "100%", v.atlas, 1.0, 1.0, 1.0, 0.0);
        ui_set_layer("flow_video", 2);
        ui_set_uv("flow_video", 0.0, 0.0, 1.0 / v.cols, 1.0 / v.rows);
        if v.audio != "" {
            audio_play_bus("flow_audio", v.audio, n.volume, false, "bgm");
        }
    }
    if k == "image" {
        ui_image("flow_image", "center", "0px", "0px", "100%", "100%", n.image, 1.0, 1.0, 1.0, 0.0);
        ui_set_layer("flow_image", 2);
    }
    if k == "menu" {
        build_menu_ui(n.background, n.hint, n.items);
    }
    if k == "settings" {
        build_settings_ui(n);
    }
}

// 场景节点的暂停菜单骨架（默认隐藏）：全屏压暗层 + 标题 / 提示 + 返回按钮
// （有下一场景时并排第二颗按钮）。不再有常驻的上下悬浮条 / 标题 / 按钮。
fn build_scene_overlay(flow, sid) {
    let n = flow.nodes[sid];
    ui_rect("flow_pause_dim", "center", "0px", "0px", "100%", "100%", 0.0, 0.0, 0.0, 0.62);
    ui_set_layer("flow_pause_dim", 3);
    text_add("flow_stitle", n.title, 0.0, 0.0, 44.0, 1.0, 0.62, 0.24);
    text_add("flow_shint", n.hint, 0.0, 0.0, 17.0, 0.80, 0.84, 0.90);
    ui_rect("flow_sbtn_0", "center", "0px", "0px", "220px", "58px", 0.020, 0.018, 0.024, 0.90);
    ui_border("flow_sbtnf_0", "center", "0px", "0px", "220px", "58px", 2.0, 0.42, 0.24, 0.11, 0.95);
    ui_set_layer("flow_sbtn_0", 5);
    ui_set_layer("flow_sbtnf_0", 6);
    text_add("flow_sbtnt_0", n.back_label, 0.0, 0.0, 26.0, 0.76, 0.80, 0.86);
    if n.next != "" {
        ui_rect("flow_sbtn_1", "center", "0px", "0px", "220px", "58px", 0.020, 0.018, 0.024, 0.90);
        ui_border("flow_sbtnf_1", "center", "0px", "0px", "220px", "58px", 2.0, 0.42, 0.24, 0.11, 0.95);
        ui_set_layer("flow_sbtn_1", 5);
        ui_set_layer("flow_sbtnf_1", 6);
        text_add("flow_sbtnt_1", n.next_label, 0.0, 0.0, 26.0, 0.76, 0.80, 0.86);
    }
    // 场景音源 HUD：显示空间音频开关与后侧声源实时遮挡 / 反射（V 切换做 A/B）。
    text_add("flow_audio_hud", "", 24.0, 24.0, 18.0, 0.55, 0.92, 1.0);
    text_add("flow_audio_hint", "", 24.0, 50.0, 15.0, 0.78, 0.84, 0.92);
    // P8：声学材质推导表（新手引导弹窗）骨架，默认随场景进入显示。
    ui_rect("flow_ac_dim", "center", "0px", "0px", "100%", "100%", 0.0, 0.0, 0.0, 0.42);
    ui_set_layer("flow_ac_dim", 7);
    ui_rect("flow_ac_panel", "center", "0px", "0px", "720px", "470px", 0.018, 0.022, 0.030, 0.96);
    ui_border("flow_ac_panel_b", "center", "0px", "0px", "720px", "470px", 2.0, 0.42, 0.24, 0.11, 0.95);
    ui_set_layer("flow_ac_panel", 8);
    ui_set_layer("flow_ac_panel_b", 9);
    text_add("flow_ac_title", "声学材质推导表 · 光学 → 声学", 0.0, 0.0, 30.0, 1.0, 0.62, 0.24);
    text_add("flow_ac_body", "", 0.0, 0.0, 17.0, 0.82, 0.88, 0.95);
    text_set_line_height("flow_ac_body", 1.35);
    text_add("flow_ac_hint", "G / 回车 关闭 · 再按 G 重新打开", 0.0, 0.0, 15.0, 0.55, 0.60, 0.68);
}

// 推导表单行：材质名 / 光学(m,r) / 声学(吸,反) / 来源。
// 0..1 → 四舍五入整数百分比（整数循环避免浮点尾数噪音，如 0.85000002 → 85%）。
fn ac_percent(v) {
    let n = 0;
    while n < 100 && v * 100.0 + 0.5 >= n + 1 {
        n = n + 1;
    }
    return n.to_string() + "%";
}

fn ac_row(label, m) {
    if !m.found {
        return label + " ｜ 未定义\n";
    }
    let opt = "m=" + ac_percent(m.metallic) + " r=" + ac_percent(m.roughness);
    let ac = ac_percent(m.absorption) + " / " + ac_percent(m.reflection);
    let line = label + " ｜ " + opt + " ｜ " + ac + " ｜ " + m.modeLabel;
    return line + "\n";
}

// 从引擎实时读取材质表生成推导表（非硬编码数值，改材质后弹窗同步变化）。
fn academy_table_text() {
    let s = "材质                 光学(metallic/roughness)    声学(absorption/reflection)    方案\n";
    s = s + "--------------------------------------------------------------------------------------\n";
    s = s + ac_row("concrete", material_acoustics("concrete"));
    s = s + ac_row("stone_pillar", material_acoustics("stone_pillar"));
    s = s + ac_row("brushed_metal", material_acoustics("brushed_metal"));
    s = s + ac_row("matte_wood", material_acoustics("matte_wood"));
    s = s + ac_row("gloss_ceramic", material_acoustics("gloss_ceramic"));
    s = s + "--------------------------------------------------------------------------------------\n";
    let ground_src = acoustics_of("ground").sourceLabel;
    let ground_mode = material_acoustics("concrete").modeLabel;
    s = s + "节点 ground 生效声学来源：" + ground_src + "（concrete · " + ground_mode + "）\n";
    s = s + "方案一 auto：光学自动推导 · 方案二 defined：按材质定义（显式覆盖）\n";
    s = s + "推导：A = 0.10 + 0.35·(r² − 0.36) − 0.05·metallic\n";
    s = s + "      R = 1 − 0.80·max(0, A − 0.10) + 0.05·metallic\n";
    s = s + "锚点：缺省光学材质 (r=0.6, m=0) → 声学 (10%, 100%)，旧场景行为不变";
    return s;
}

// 弹窗显隐：面板走 visible，文本走 alpha。
fn set_academy_visible(on) {
    ui_set_visible("flow_ac_dim", on);
    ui_set_visible("flow_ac_panel", on);
    ui_set_visible("flow_ac_panel_b", on);
    let a = 0.0;
    if on {
        a = 1.0;
    }
    text_set_alpha("flow_ac_title", a);
    text_set_alpha("flow_ac_body", a);
    text_set_alpha("flow_ac_hint", a);
}

// 推导表弹窗布局：居中面板 + 标题 / 表格正文 / 底部提示。
fn layout_academy(sw, sh) {
    let k = layout_scale(sh);
    let pw = px((720.0 * k).round());
    let ph = px((470.0 * k).round());
    ui_set_size("flow_ac_panel", pw, ph);
    ui_set_pos("flow_ac_panel", "0px", px(-10.0 * k));
    ui_set_size("flow_ac_panel_b", pw, ph);
    ui_set_pos("flow_ac_panel_b", "0px", px(-10.0 * k));
    let top = sh * 0.5 - 245.0 * k;
    let title_size = 30.0 * k;
    let body_size = 17.0 * k;
    let hint_size = 15.0 * k;
    text_set_size("flow_ac_title", title_size);
    text_set_pos("flow_ac_title", center_x(sw, "flow_ac_title", title_size), top + 28.0 * k);
    text_set_size("flow_ac_body", body_size);
    text_set_pos("flow_ac_body", sw * 0.5 - 322.0 * k, top + 86.0 * k);
    text_set_size("flow_ac_hint", hint_size);
    text_set_pos("flow_ac_hint", center_x(sw, "flow_ac_hint", hint_size), top + 426.0 * k);
}

// 场景音源：三个可见标记物上挂空间声源并循环播放；打开物理后端让运行时探针
// 用场景里的柱子对后侧声源做遮挡 / 反射（声源绑定与探针按场景频道体系过滤）。
fn start_scene_audio() {
    if physics_backend() != "rapier" {
        physics_set_backend("rapier");
    }
    physics_set_enabled(true);
    // 演示用线性衰减 + 30m 上限：逆距离在 10m 外衰减过快，后侧声源约 21.9m 处会听不见反射。
    audio_spatial_attach_node("audio_left", "audio_emitter_left", 1.0, 30.0);
    audio_spatial_attach_node("audio_right", "audio_emitter_right", 1.0, 30.0);
    audio_spatial_attach_node("audio_back", "audio_emitter_back", 1.0, 30.0);
    // 异频道演示声源：节点 channels = ["other"]，默认听者（default）听不到，按 C 切听者频道可听。
    audio_spatial_attach_node("audio_ghost", "audio_emitter_ghost", 1.0, 30.0);
    audio_spatial_set_model("audio_left", "linear");
    audio_spatial_set_model("audio_right", "linear");
    audio_spatial_set_model("audio_back", "linear");
    audio_spatial_set_model("audio_ghost", "linear");
    audio_play_bus("audio_left", "assets/audio/ear_test/test_voice.wav", 0.85, true, "sfx");
    audio_play_bus("audio_right", "assets/audio/ear_test/test_voice.wav", 0.85, true, "sfx");
    audio_play_bus("audio_back", "assets/audio/ambience.wav", 0.9, true, "sfx");
    audio_play_bus("audio_ghost", "assets/audio/ear_test/test_voice.wav", 0.8, true, "sfx");
    audio_spatial_set_fx("audio_left", 0.9, 0.3, 12.0, true);
    audio_spatial_set_fx("audio_right", 0.9, 0.3, 12.0, true);
    audio_spatial_set_fx("audio_back", 0.9, 0.45, 12.0, true);
    audio_spatial_set_fx("audio_ghost", 0.9, 0.3, 12.0, true);
    log("[flow] action=scene_audio on=true");
}

fn scene_audio_hud_text() {
    let n = audio_spatial_count();
    if !audio_spatial_enabled() {
        return "空间音频：关（V 切换） · 声源 " + n.to_string() + " 路扁平混音（居中 / 等音量 / 无遮挡）";
    }
    let head = "空间音频：开（V 切换） · 声源 " + n.to_string() + " 路 · 后侧声源 ";
    let tail = audio_spatial_debug("audio_back");
    let ghost = " · 异频道声源 " + audio_spatial_debug("audio_ghost");
    let ch = " · 听者频道 " + audio_spatial_listener_channel();
    return head + tail + ghost + ch;
}

fn update_scene_audio() {
    if key_pressed("v") {
        let now = !audio_spatial_enabled();
        audio_spatial_set_enabled(now);
        audio_save_config();
        log("[flow] action=spatial_toggle on=" + now.to_string());
    }
    // C：切换听者频道覆盖（默认 "" = 跟随主视角 default；"other" = 只听到异频道演示声源）。
    if key_pressed("c") {
        if audio_spatial_listener_channel() == "other" {
            audio_spatial_set_listener_channel("");
            log("[flow] action=listener_channel value=default");
        }
        if audio_spatial_listener_channel() != "other" {
            audio_spatial_set_listener_channel("other");
            log("[flow] action=listener_channel value=other");
        }
    }
    text_set("flow_audio_hud", scene_audio_hud_text());
    text_set("flow_audio_hint", "HRTF：" + audio_hrtf_info() + " · 交互频道：" + audio_spatial_listener_channel() + "（C 切换） · G 推导表 · 探针 " + audio_spatial_probe_stats());
}

// 暂停菜单显隐：UI 元素走 visible（不可见时也不参与命中测试），文本走 alpha。
fn set_pause_visible(on, has_next) {
    ui_set_visible("flow_pause_dim", on);
    ui_set_visible("flow_sbtn_0", on);
    ui_set_visible("flow_sbtnf_0", on);
    if has_next {
        ui_set_visible("flow_sbtn_1", on);
        ui_set_visible("flow_sbtnf_1", on);
    }
    let title_a = 0.0;
    let hint_a = 0.0;
    let label_a = 0.0;
    if on {
        title_a = 1.0;
        hint_a = 0.85;
        label_a = 1.0;
    }
    text_set_alpha("flow_stitle", title_a);
    text_set_alpha("flow_shint", hint_a);
    text_set_alpha("flow_sbtnt_0", label_a);
    if has_next {
        text_set_alpha("flow_sbtnt_1", label_a);
    }
}

// 暂停菜单唤出 / 关闭键：Esc、手柄 Start、返回动作键（默认退格）。
fn pause_key_pressed() {
    if key_pressed("esc") { return true; }
    if pad_pressed("start") { return true; }
    action_pressed("back")
}

// ---------------------------------------------------------------- 每帧布局

fn layout_skip(sw, sh) {
    let k = layout_scale(sh);
    let skip_size = 16.0 * k;
    text_set_size("flow_t_skip", skip_size);
    text_set_pos("flow_t_skip", right_x(sw, 28.0, "flow_t_skip", skip_size), sh - 44.0 * k);
}

fn layout_menu(sw, sh, count) {
    let k = layout_scale(sh);
    let cf = count;
    let bw = px((380.0 * k).round());
    let bh = px((62.0 * k).round());
    let gap = 18.0 * k;
    let total = cf * 62.0 * k + (cf - 1.0) * gap;
    let top = sh * 0.5 - total * 0.5 + 20.0 * k;
    let label_size = 28.0 * k;
    for i in 0..count {
        let s = i.to_string();
        let rk = "flow_btn_" + s;
        let fk = "flow_btnf_" + s;
        let lk = "flow_btnt_" + s;
        let cy = top + i * (62.0 * k + gap) + 31.0 * k;
        let oy = px(cy - sh * 0.5);
        ui_set_size(rk, bw, bh);
        ui_set_pos(rk, "0px", oy);
        ui_set_size(fk, bw, bh);
        ui_set_pos(fk, "0px", oy);
        ui_set_border(fk, 2.0 * k);
        text_set_size(lk, label_size);
        text_set_pos(lk, center_x(sw, lk, label_size), cy - 19.0 * k);
    }
    let title_size = 104.0 * k;
    let sub_size = 24.0 * k;
    let hint_size = 16.0 * k;
    text_set_size("flow_t_menu_title", title_size);
    text_set_pos("flow_t_menu_title", center_x(sw, "flow_t_menu_title", title_size), sh * 0.12);
    text_set_size("flow_t_menu_sub", sub_size);
    text_set_pos("flow_t_menu_sub", center_x(sw, "flow_t_menu_sub", sub_size), sh * 0.12 + 132.0 * k);
    text_set_size("flow_t_menu_hint", hint_size);
    text_set_pos("flow_t_menu_hint", center_x(sw, "flow_t_menu_hint", hint_size), sh - 56.0 * k);
}

fn layout_scene(sw, sh, has_next) {
    let k = layout_scale(sh);
    let title_size = 44.0 * k;
    let hint_size = 17.0 * k;
    let label_size = 26.0 * k;
    text_set_size("flow_stitle", title_size);
    text_set_pos("flow_stitle", center_x(sw, "flow_stitle", title_size), sh * 0.24);
    let bw = px((220.0 * k).round());
    let bh = px((58.0 * k).round());
    let by = sh * 0.5;
    let oy = px(by - sh * 0.5);
    let off0 = 0.0;
    if has_next {
        off0 = -120.0 * k;
    }
    ui_set_size("flow_sbtn_0", bw, bh);
    ui_set_pos("flow_sbtn_0", px(off0), oy);
    ui_set_size("flow_sbtnf_0", bw, bh);
    ui_set_pos("flow_sbtnf_0", px(off0), oy);
    ui_set_border("flow_sbtnf_0", 2.0 * k);
    text_set_size("flow_sbtnt_0", label_size);
    text_set_pos("flow_sbtnt_0", center_x(sw, "flow_sbtnt_0", label_size) + off0, by - 18.0 * k);
    if has_next {
        let off1 = 120.0 * k;
        ui_set_size("flow_sbtn_1", bw, bh);
        ui_set_pos("flow_sbtn_1", px(off1), oy);
        ui_set_size("flow_sbtnf_1", bw, bh);
        ui_set_pos("flow_sbtnf_1", px(off1), oy);
        ui_set_border("flow_sbtnf_1", 2.0 * k);
        text_set_size("flow_sbtnt_1", label_size);
        text_set_pos("flow_sbtnt_1", center_x(sw, "flow_sbtnt_1", label_size) + off1, by - 18.0 * k);
    }
    text_set_size("flow_shint", hint_size);
    text_set_pos("flow_shint", center_x(sw, "flow_shint", hint_size), by + 96.0 * k);
}

// 隐藏一行设置项（不在当前分类里）：UI 元素设不可见，文本 alpha 归零。
fn hide_setting_row(i) {
    let s = i.to_string();
    ui_set_visible("flow_optl_" + s, false);
    ui_set_visible("flow_optlf_" + s, false);
    ui_set_visible("flow_optr_" + s, false);
    ui_set_visible("flow_optrf_" + s, false);
    text_set_alpha("flow_opta_" + s, 0.0);
    text_set_alpha("flow_optb_" + s, 0.0);
    text_set_alpha("flow_optn_" + s, 0.0);
    text_set_alpha("flow_optv_" + s, 0.0);
}

// 显示一行设置项（切回所属分类时恢复可见）。
fn show_setting_row(i) {
    let s = i.to_string();
    ui_set_visible("flow_optl_" + s, true);
    ui_set_visible("flow_optlf_" + s, true);
    ui_set_visible("flow_optr_" + s, true);
    ui_set_visible("flow_optrf_" + s, true);
    text_set_alpha("flow_opta_" + s, 1.0);
    text_set_alpha("flow_optb_" + s, 1.0);
    text_set_alpha("flow_optn_" + s, 1.0);
    text_set_alpha("flow_optv_" + s, 1.0);
}

// 排一行设置项：左箭头 / 右箭头 / 标签 / 值（值文本居中按实测宽度算）。
fn layout_setting_row(sw, sh, i, row, top, row_h, k) {
    let s = i.to_string();
    let lk = "flow_optl_" + s;
    let lf = "flow_optlf_" + s;
    let rk = "flow_optr_" + s;
    let rf = "flow_optrf_" + s;
    let ak = "flow_opta_" + s;
    let bk = "flow_optb_" + s;
    let nk = "flow_optn_" + s;
    let vk = "flow_optv_" + s;
    let label_size = (26.0 * k).min(row_h * 0.78);
    let arrow_size = (22.0 * k).min(row_h * 0.68);
    let bw = px((row_h * 1.05).min(42.0 * k).round());
    let bh = px((row_h * 0.82).min(42.0 * k).round());
    let cy = top + row * row_h + row_h * 0.5;
    let oy = px(cy - sh * 0.5);
    text_set_size(nk, label_size);
    text_set_pos(nk, sw * 0.5 - 330.0 * k, cy - label_size * 0.68);
    let lx = sw * 0.5 + 110.0 * k;
    let rx = sw * 0.5 + 340.0 * k;
    // 箭头按钮是 "center" 锚点：ui_set_pos 收的是相对屏幕中心的偏移，不是绝对坐标。
    let lox = px(lx - sw * 0.5);
    let rox = px(rx - sw * 0.5);
    ui_set_size(lk, bw, bh);
    ui_set_pos(lk, lox, oy);
    ui_set_size(lf, bw, bh);
    ui_set_pos(lf, lox, oy);
    ui_set_border(lf, 2.0 * k);
    ui_set_size(rk, bw, bh);
    ui_set_pos(rk, rox, oy);
    ui_set_size(rf, bw, bh);
    ui_set_pos(rf, rox, oy);
    ui_set_border(rf, 2.0 * k);
    let ax = lx - text_width(text_content(ak), arrow_size) * 0.5;
    let bx = rx - text_width(text_content(bk), arrow_size) * 0.5;
    let vx = sw * 0.5 + 225.0 * k - text_width(text_content(vk), label_size) * 0.5;
    text_set_size(ak, arrow_size);
    text_set_pos(ak, ax, cy - arrow_size * 0.68);
    text_set_size(bk, arrow_size);
    text_set_pos(bk, bx, cy - arrow_size * 0.68);
    text_set_size(vk, label_size);
    text_set_pos(vk, vx, cy - label_size * 0.68);
}

// 设置页布局：标题 + 分类页签 + 当前分类的选项行（左标签 / 值 / 左右箭头）+ 返回按钮 + 提示。
// `vis` 是当前分类可见的选项下标；不在 `vis` 里的行隐藏（visible=false 不参与命中测试）。
fn layout_settings(sw, sh, opts, vis) {
    let k = layout_scale(sh);
    // 分类页签（显示 / 音效 / 控制）：居中的三颗按钮。
    let tab_cy = sh * 0.11 + 92.0 * k;
    let tab_w = px((150.0 * k).round());
    let tab_h = px((44.0 * k).round());
    let tab_size = 22.0 * k;
    for t in 0..3 {
        let s = t.to_string();
        let cx = sw * 0.5 + (t - 1) * 166.0 * k;
        let ox = px(cx - sw * 0.5);
        let oy = px(tab_cy - sh * 0.5);
        let rk = "flow_tab_" + s;
        let fk = "flow_tabf_" + s;
        let tk = "flow_tabt_" + s;
        ui_set_size(rk, tab_w, tab_h);
        ui_set_pos(rk, ox, oy);
        ui_set_size(fk, tab_w, tab_h);
        ui_set_pos(fk, ox, oy);
        ui_set_border(fk, 2.0 * k);
        text_set_size(tk, tab_size);
        text_set_pos(tk, cx - text_width(text_content(tk), tab_size) * 0.5, tab_cy - 15.0 * k);
    }
    let count = vis.len();
    let row_h = 50.0 * k;
    if count > 10 {
        row_h = 350.0 * k / 13.0;
    }
    if count > 9 && count <= 10 {
        row_h = 350.0 * k / 12.0;
    }
    if count > 7 && count <= 9 {
        row_h = 350.0 * k / 9.0;
    }
    let total = count * row_h;
    let top = 200.0 * k + (350.0 * k - total) * 0.5;
    for i in 0..opts.len() {
        let row = -1;
        for r in 0..count {
            if vis[r] == i {
                row = r;
            }
        }
        if row < 0 {
            hide_setting_row(i);
        }
        if row >= 0 {
            show_setting_row(i);
            layout_setting_row(sw, sh, i, row, top, row_h, k);
        }
    }
    let title_size = 52.0 * k;
    let hint_size = 16.0 * k;
    text_set_size("flow_t_set_title", title_size);
    text_set_pos("flow_t_set_title", center_x(sw, "flow_t_set_title", title_size), sh * 0.085);
    text_set_size("flow_t_set_hint", hint_size);
    text_set_pos("flow_t_set_hint", center_x(sw, "flow_t_set_hint", hint_size), sh - 44.0 * k);
    let btn_w = px((220.0 * k).round());
    let btn_h = px((58.0 * k).round());
    let by = 200.0 * k + 350.0 * k + 44.0 * k;
    let boy = px(by - sh * 0.5);
    ui_set_size("flow_sbtn_0", btn_w, btn_h);
    ui_set_pos("flow_sbtn_0", "0px", boy);
    ui_set_size("flow_sbtnf_0", btn_w, btn_h);
    ui_set_pos("flow_sbtnf_0", "0px", boy);
    ui_set_border("flow_sbtnf_0", 2.0 * k);
    text_set_size("flow_sbtnt_0", 26.0 * k);
    text_set_pos("flow_sbtnt_0", center_x(sw, "flow_sbtnt_0", 26.0 * k), by - 18.0 * k);
}

// ---------------------------------------------------------------- 设置应用

// 分辨率档位 → 窗口尺寸请求（只认 flow.rs 校验过的五档）。
fn apply_resolution(value) {
    if value == "1280x720" {
        window_set_size(1280, 720);
        return;
    }
    if value == "1600x900" {
        window_set_size(1600, 900);
        return;
    }
    if value == "1920x1080" {
        window_set_size(1920, 1080);
        return;
    }
    if value == "2560x1440" {
        window_set_size(2560, 1440);
        return;
    }
    if value == "960x540" {
        window_set_size(960, 540);
        return;
    }
    log("[flow] warn=unsupported_resolution value=" + value);
}

fn apply_ssao(on) {
    if on {
        set_ssao(true, 0.6, 0.03, 1.0, 8);
        return;
    }
    set_ssao_enabled(false);
}

fn apply_exposure(value) {
    if value == "0.0" {
        set_exposure(0.0);
        return;
    }
    if value == "0.5" {
        set_exposure(0.5);
        return;
    }
    if value == "1.0" {
        set_exposure(1.0);
        return;
    }
    if value == "1.5" {
        set_exposure(1.5);
        return;
    }
}

// 应用 HRTF 数据集选择：demo 加载演示数据集（兼容测试工作目录），builtin 清除回退合成 HRIR。
fn apply_hrtf_value(value) {
    if value == "builtin" {
        audio_hrtf_clear();
        return;
    }
    let ok = audio_hrtf_load("assets/audio/hrtf/hrtf.txt");
    if !ok {
        audio_hrtf_load("../../assets/audio/hrtf/hrtf.txt");
    }
}

// 应用一项设置：先写会话设置（跨场景保留），再落到引擎运行态，最后放反馈音。
fn apply_option(key, value, click_sfx) {
    settings_set(key, value);
    if key == "resolution" {
        apply_resolution(value);
    }
    if key == "tonemap" {
        set_tonemap(value);
    }
    if key == "bloom" {
        set_bloom(value == "on", 1.0, 0.5, 0.8);
    }
    if key == "fxaa" {
        set_fxaa(value == "on");
    }
    if key == "ssao" {
        apply_ssao(value == "on");
    }
    if key == "exposure" {
        apply_exposure(value);
    }
    if key == "sound" {
        audio_set_enabled(value == "on");
    }
    if key == "volume" {
        audio_set_master_volume(volume_of(value));
    }
    if key == "audio_profile" {
        audio_set_profile(value);
    }
    if key == "bgm_volume" {
        audio_set_bus_volume("bgm", volume_of(value));
    }
    if key == "sfx_volume" {
        audio_set_bus_volume("sfx", volume_of(value));
    }
    if key == "ui_volume" {
        audio_set_bus_volume("ui", volume_of(value));
    }
    if key == "audio_test" {
        // 每次触发都先停旧实例再重播当前模式的测试音（循环 1 遍完整测试混音）。
        audio_stop("flow_audio_test");
        audio_play_bus("flow_audio_test", "assets/audio/ear_test/test_mix.wav", 1.0, false, "sfx");
    }
    if key == "spatial" {
        audio_spatial_set_enabled(value == "on");
    }
    if key == "hrtf" {
        apply_hrtf_value(value);
    }
    if key == "reflection" {
        audio_spatial_set_reflection_gain(volume_of(value));
    }
    if key == "probe" {
        audio_spatial_set_probe_enabled(value == "on");
    }
    if key == "energy_viz" {
        audio_spatial_set_energy_viz(value == "on");
    }
    if key == "sound" || key == "volume" || key == "audio_profile" {
        audio_save_config();
    }
    if key == "bgm_volume" || key == "sfx_volume" || key == "ui_volume" {
        audio_save_config();
    }
    if key == "spatial" || key == "hrtf" || key == "reflection" || key == "probe" || key == "energy_viz" {
        audio_save_config();
    }
    if key == "pad_layout" {
        pad_set_layout(value);
    }
    if audio_enabled() {
        audio_play_bus("flow_click", click_sfx, 0.8, false, "ui");
    }
}

// 恢复显示类设置（后处理；分辨率由窗口保持）。
fn restore_display_settings() {
    let tm = settings_get("tonemap", "");
    if tm != "" {
        set_tonemap(tm);
        log("[flow] action=restore key=tonemap value=" + tm);
    }
    let bl = settings_get("bloom", "");
    if bl != "" {
        set_bloom(bl == "on", 1.0, 0.5, 0.8);
        log("[flow] action=restore key=bloom value=" + bl);
    }
    let fx = settings_get("fxaa", "");
    if fx != "" {
        set_fxaa(fx == "on");
        log("[flow] action=restore key=fxaa value=" + fx);
    }
    let sa = settings_get("ssao", "");
    if sa != "" {
        apply_ssao(sa == "on");
        log("[flow] action=restore key=ssao value=" + sa);
    }
    let ex = settings_get("exposure", "");
    if ex != "" {
        apply_exposure(ex);
        log("[flow] action=restore key=exposure value=" + ex);
    }
}

// 首次进入时把引擎当前音频状态（可能来自 _ref/audio_settings.json）回填到会话设置，
// 保证设置页显示值与实际生效值一致。
fn sync_audio_settings_from_engine() {
    if settings_get("sound", "") == "" {
        if audio_enabled() {
            settings_set("sound", "on");
        }
        if !audio_enabled() {
            settings_set("sound", "off");
        }
    }
    if settings_get("volume", "") == "" {
        settings_set("volume", percent_label(audio_master_volume()));
    }
    if settings_get("audio_profile", "") == "" {
        settings_set("audio_profile", audio_profile());
    }
    if settings_get("bgm_volume", "") == "" {
        settings_set("bgm_volume", percent_label(audio_bus_volume("bgm")));
    }
    if settings_get("sfx_volume", "") == "" {
        settings_set("sfx_volume", percent_label(audio_bus_volume("sfx")));
    }
    if settings_get("ui_volume", "") == "" {
        settings_set("ui_volume", percent_label(audio_bus_volume("ui")));
    }
    if settings_get("spatial", "") == "" {
        if audio_spatial_enabled() {
            settings_set("spatial", "on");
        }
        if !audio_spatial_enabled() {
            settings_set("spatial", "off");
        }
    }
    if settings_get("hrtf", "") == "" {
        if audio_hrtf_choice() == "demo" {
            settings_set("hrtf", "demo");
        }
        if audio_hrtf_choice() != "demo" {
            settings_set("hrtf", "builtin");
        }
    }
    if settings_get("reflection", "") == "" {
        settings_set("reflection", percent_label(audio_spatial_reflection_gain()));
    }
    if settings_get("probe", "") == "" {
        if audio_spatial_probe_enabled() {
            settings_set("probe", "on");
        }
        if !audio_spatial_probe_enabled() {
            settings_set("probe", "off");
        }
    }
    if settings_get("energy_viz", "") == "" {
        if audio_spatial_energy_viz() {
            settings_set("energy_viz", "on");
        }
        if !audio_spatial_energy_viz() {
            settings_set("energy_viz", "off");
        }
    }
}

// 恢复音效类设置：开关 / 总音量 / 音效模式 / 分路音量。
fn restore_audio_settings() {
    sync_audio_settings_from_engine();
    let snd = settings_get("sound", "");
    if snd != "" {
        audio_set_enabled(snd == "on");
        log("[flow] action=restore key=sound value=" + snd);
    }
    let vol = settings_get("volume", "");
    if vol != "" {
        audio_set_master_volume(volume_of(vol));
        log("[flow] action=restore key=volume value=" + vol);
    }
    let prof = settings_get("audio_profile", "");
    if prof != "" {
        audio_set_profile(prof);
        log("[flow] action=restore key=audio_profile value=" + prof);
    }
    let bgm = settings_get("bgm_volume", "");
    if bgm != "" {
        audio_set_bus_volume("bgm", volume_of(bgm));
        log("[flow] action=restore key=bgm_volume value=" + bgm);
    }
    let sfx = settings_get("sfx_volume", "");
    if sfx != "" {
        audio_set_bus_volume("sfx", volume_of(sfx));
        log("[flow] action=restore key=sfx_volume value=" + sfx);
    }
    let ui = settings_get("ui_volume", "");
    if ui != "" {
        audio_set_bus_volume("ui", volume_of(ui));
        log("[flow] action=restore key=ui_volume value=" + ui);
    }
    let sp = settings_get("spatial", "");
    if sp != "" {
        audio_spatial_set_enabled(sp == "on");
        log("[flow] action=restore key=spatial value=" + sp);
    }
    let hr = settings_get("hrtf", "");
    if hr != "" {
        apply_hrtf_value(hr);
        log("[flow] action=restore key=hrtf value=" + hr);
    }
    let rg = settings_get("reflection", "");
    if rg != "" {
        audio_spatial_set_reflection_gain(volume_of(rg));
        log("[flow] action=restore key=reflection value=" + rg);
    }
    let pr = settings_get("probe", "");
    if pr != "" {
        audio_spatial_set_probe_enabled(pr == "on");
        log("[flow] action=restore key=probe value=" + pr);
    }
    let ev = settings_get("energy_viz", "");
    if ev != "" {
        audio_spatial_set_energy_viz(ev == "on");
        log("[flow] action=restore key=energy_viz value=" + ev);
    }
}

// 恢复控制类设置：手柄布局与自定义键位绑定。
fn restore_control_settings() {
    let ly = settings_get("pad_layout", "");
    if ly != "" {
        pad_set_layout(ly);
    }
    let acts = ["confirm", "back", "up", "down", "left", "right"];
    for a in acts {
        let v = settings_get("bind." + a, "");
        if v != "" {
            bind_set(a, v);
            log("[flow] action=restore key=bind." + a + " value=" + v);
        }
    }
}

// on_start 时把会话里保存过的设置重新应用一遍：
// 场景切换会加载新的场景文档（postfx 被场景自带的覆盖），on_start 重跑时靠这里恢复。
fn restore_settings() {
    restore_display_settings();
    restore_audio_settings();
    restore_control_settings();
}

// 按会话设置初始化各行当前取值下标（没保存过则取首个候选值；绑定行无候选值取 0）。
fn init_option_indices(n) {
    let out = [];
    for o in n.options {
        let def = "";
        if o.choices.len() > 0 {
            def = o.choices[0];
        }
        let cur = settings_get(o.key, def);
        let idx = 0;
        for j in 0..o.choices.len() {
            if o.choices[j] == cur {
                idx = j;
            }
        }
        out.push(idx);
    }
    out
}

// ---------------------------------------------------------------- 节点交互（小函数，保持嵌套浅）

// 菜单节点每帧：排布 + 悬停/选中样式 + 收集点击结果，返回 [sound_on, 目标节点 id, 选中项]。
// 键盘：↑↓ 切换选中项，回车/空格激活选中项（默认第 0 项，保持「回车开始游戏」的习惯）。
fn update_menu(n, sw, sh, sound_on, click_sfx, sel) {
    let items = n.items;
    let count = items.len();
    layout_menu(sw, sh, count);
    let dim = fit_dim(sw, sh, 1.0);
    ui_set_size("flow_menu_bg", px(dim[0]), px(dim[1]));
    text_set_alpha("flow_t_menu_title", 1.0);
    text_set_alpha("flow_t_menu_sub", 0.85);
    text_set_alpha("flow_t_menu_hint", 0.75);
    let sound = sound_on;
    let activated = "";
    let cur = sel;
    if cur < 0 {
        cur = 0;
    }
    if cur >= count {
        cur = 0;
    }
    if action_pressed("up") {
        cur = (cur - 1 + count) % count;
    }
    if action_pressed("down") {
        cur = (cur + 1) % count;
    }
    for i in 0..count {
        let s = i.to_string();
        let rk = "flow_btn_" + s;
        let fk = "flow_btnf_" + s;
        let lk = "flow_btnt_" + s;
        let hovered = btn_hover(rk, fk) || i == cur;
        style_button(rk, fk, lk, hovered);
        if btn_click(rk, fk) {
            cur = i;
            let it = items[i];
            if it.action == "goto" {
                activated = it.target;
            }
            if it.action == "toggle_sound" {
                sound = toggle_sound_item(lk, it.label, it.alt_label, sound, click_sfx);
            }
        }
    }
    if activated == "" && action_pressed("confirm") {
        let it = items[cur];
        if it.action == "goto" {
            activated = it.target;
        }
        if it.action == "toggle_sound" {
            let s = cur.to_string();
            sound = toggle_sound_item("flow_btnt_" + s, it.label, it.alt_label, sound, click_sfx);
        }
    }
    [sound, activated, cur]
}

// 设置节点每帧：分类页签 + 选中行 / 箭头样式 + 左右切换并即时应用 + 键位录制，
// 返回 [选中行, 各行下标, 是否返回, 当前分类, 正在录制的动作]。
fn update_settings(flow, n, sw, sh, sel, vals, click_sfx, cat, capture) {
    let opts = n.options;
    let vis = visible_options(opts, cat);
    let count = vis.len();
    layout_settings(sw, sh, opts, vis);
    let dim = fit_dim(sw, sh, 1.0);
    ui_set_size("flow_set_bg", px(dim[0]), px(dim[1]));
    text_set_alpha("flow_t_set_title", 1.0);
    text_set_alpha("flow_t_set_hint", 0.75);
    style_button("flow_sbtn_0", "flow_sbtnf_0", "flow_sbtnt_0", btn_hover("flow_sbtn_0", "flow_sbtnf_0"));
    let back = false;
    let cur_cat = cat;
    let cur_cap = capture;
    let cur_sel = sel;
    // 本帧开始时是否处于键位录制态：录制帧（含刚录完的同一帧）不处理其它导航，
    // 否则刚绑上的新键会在同一帧被当成 confirm 再触发一次。
    let allow_nav = capture == "";
    // 分类页签：点击切换（录制键位时不响应）；切分类后选中行回到第一行。
    for t in 0..3 {
        let s = t.to_string();
        let rk = "flow_tab_" + s;
        let fk = "flow_tabf_" + s;
        style_tab(t, t == cur_cat);
        if allow_nav && btn_click(rk, fk) && t != cur_cat {
            cur_cat = t;
            cur_sel = 0;
            audio_play_bus("flow_click", click_sfx, 0.8, false, "ui");
            log("[flow] action=settings_tab value=" + s);
        }
    }
    if allow_nav && btn_click("flow_sbtn_0", "flow_sbtnf_0") {
        back = true;
    }
    // 录制键位：本帧按下什么就绑什么（Esc 取消），录制期间不处理其它导航。
    if cur_cap != "" {
        let polled = poll_bind_capture(cur_cap);
        let ev = polled[1];
        if ev != "" {
            cur_cap = polled[0];
            if ev == "cancel" {
                log("[flow] action=bind_cancel");
            }
            if ev != "cancel" {
                audio_play_bus("flow_click", click_sfx, 0.8, false, "ui");
                log("[flow] action=" + ev);
            }
        }
    }
    if allow_nav && action_pressed("back") {
        back = true;
    }
    if allow_nav && key_pressed("esc") {
        back = true;
    }
    if allow_nav && key_pressed("tab") {
        cur_cat = (cur_cat + 1) % 3;
        cur_sel = 0;
        audio_play_bus("flow_click", click_sfx, 0.8, false, "ui");
    }
    if cur_sel < 0 {
        cur_sel = 0;
    }
    if cur_sel >= count {
        cur_sel = 0;
    }
    let delta = 0;
    let confirm = false;
    if allow_nav {
        if action_pressed("up") && cur_sel > 0 {
            cur_sel = cur_sel - 1;
        }
        if action_pressed("down") && cur_sel < count - 1 {
            cur_sel = cur_sel + 1;
        }
        if action_pressed("left") {
            delta = -1;
        }
        if action_pressed("right") {
            delta = 1;
        }
        if action_pressed("confirm") {
            confirm = true;
        }
    }
    let new_vals = [];
    for i in 0..opts.len() {
        new_vals.push(vals[i]);
    }
    for r in 0..count {
        let oi = vis[r];
        let o = opts[oi];
        let step = 0;
        if allow_nav {
            step = row_step(oi, r, cur_sel, delta, confirm, cur_cap);
        }
        let handled = handle_setting_row(o, oi, r, cur_sel, step, cur_cap, vals, click_sfx);
        cur_cap = handled[0];
        new_vals[oi] = handled[1];
    }
    // 值文本变了宽度也会变，重新对齐一次居中位置。
    layout_settings(sw, sh, opts, vis);
    [cur_sel, new_vals, back, cur_cat, cur_cap]
}

fn toggle_sound_item(label_key, on_label, off_label, sound_on, click_sfx) {
    if sound_on {
        audio_set_master_volume(0.0);
        text_set(label_key, off_label);
        log("[flow] action=sound on=false");
        return false;
    }
    audio_set_master_volume(volume_of(settings_get("volume", "100")));
    text_set(label_key, on_label);
    audio_play_bus("flow_click", click_sfx, 0.8, false, "ui");
    log("[flow] action=sound on=true");
    true
}

// 场景节点每帧：暂停菜单默认隐藏；暂停键唤出（同时 set_world_paused(true) 暂停场景世界），
// 再按一次关闭并恢复；菜单里 ↑↓ / ←→ 选按钮、确认键或点击触发返回 / 下一场景。
// 返回 [是否展开, 当前选中按钮]。
fn update_scene(flow, sid, sw, sh, open, sel, click_sfx) {
    let n = flow.nodes[sid];
    let has_next = n.next != "";
    let cur_open = open;
    let cur_sel = sel;
    let count = 1;
    if has_next {
        count = 2;
    }
    if !cur_open {
        if pause_key_pressed() {
            cur_open = true;
            cur_sel = 0;
            set_world_paused(true);
            audio_play_bus("flow_click", click_sfx, 0.8, false, "ui");
            log("[flow] action=pause open=true");
        }
        set_pause_visible(cur_open, has_next);
        if cur_open {
            layout_scene(sw, sh, has_next);
        }
        return [cur_open, cur_sel];
    }
    if scene_command_pending() {
        return [cur_open, cur_sel];
    }
    layout_scene(sw, sh, has_next);
    set_pause_visible(true, has_next);
    style_button("flow_sbtn_0", "flow_sbtnf_0", "flow_sbtnt_0", cur_sel == 0 || btn_hover("flow_sbtn_0", "flow_sbtnf_0"));
    if has_next {
        style_button("flow_sbtn_1", "flow_sbtnf_1", "flow_sbtnt_1", cur_sel == 1 || btn_hover("flow_sbtn_1", "flow_sbtnf_1"));
    }
    if pause_key_pressed() {
        set_world_paused(false);
        set_pause_visible(false, has_next);
        log("[flow] action=pause open=false");
        return [false, 0];
    }
    if action_pressed("up") || action_pressed("left") {
        cur_sel = (cur_sel - 1 + count) % count;
    }
    if action_pressed("down") || action_pressed("right") {
        cur_sel = (cur_sel + 1) % count;
    }
    let activate = -1;
    if btn_click("flow_sbtn_0", "flow_sbtnf_0") {
        activate = 0;
    }
    if has_next && btn_click("flow_sbtn_1", "flow_sbtnf_1") {
        activate = 1;
    }
    if action_pressed("confirm") {
        activate = cur_sel;
    }
    if activate == 0 {
        log("[flow] action=pause_back target=" + n.back);
        scene_back_action(flow, n.back);
        return [false, 0];
    }
    if activate == 1 && has_next {
        log("[flow] action=pause_switch target=" + n.next);
        let next_node = flow.nodes[n.next];
        scene_switch(next_node.scene);
        return [false, 0];
    }
    return [cur_open, cur_sel];
}

// 返回按钮语义：回到 back 节点。
//   back 是场景节点：栈下方正好是它就弹栈（scene_back），否则切过去（scene_switch）。
//   back 是展示节点：栈下方是流程层就弹栈，由流程层 on_start 恢复到 back；
//                   栈下方是别的场景就推一层流程层（flow.scene_path），同样由 on_start 恢复。
fn scene_back_action(flow, back) {
    if back == "" {
        return;
    }
    let bnode = flow.nodes[back];
    let names = scene_stack_names();
    let idx = scene_stack_index();
    let below = "";
    if idx > 0 {
        below = names[idx - 1];
    }
    let mode = "flow";
    if bnode.kind == "scene" {
        mode = "switch";
        if idx > 0 && below.contains(bnode.marker) {
            mode = "back";
        }
    }
    if bnode.kind != "scene" && idx > 0 && below == flow.scene {
        mode = "back";
    }
    if mode == "back" {
        log("[flow] action=back target=" + back);
        scene_back();
        return;
    }
    if mode == "switch" {
        log("[flow] action=switch target=" + back);
        scene_switch(bnode.scene);
        return;
    }
    log("[flow] action=flow target=" + back);
    scene_switch(flow.scene_path);
}

// 流程层 on_start：按场景栈找回「从哪个 scene 节点回来的」，落到它的 back 目标（不重播片头）。
fn resume_target(flow) {
    let names = scene_stack_names();
    let idx = scene_stack_index();
    // 被 scene_back() 弹回：去程场景层在游标上方（idx+1）；被 scene_switch 推回：在下方（idx-1）。
    let prev = "";
    if idx >= 0 && idx + 1 < names.len() {
        prev = scene_node_for_scene(flow, names[idx + 1]);
    }
    if prev == "" && idx > 0 {
        prev = scene_node_for_scene(flow, names[idx - 1]);
    }
    if prev == "" {
        return "";
    }
    let back = flow.nodes[prev].back;
    if back == "" {
        return "";
    }
    if flow.nodes[back].kind == "scene" {
        return "";
    }
    back
}

// ---------------------------------------------------------------- 生命周期

fn on_start() {
    text_clear();
    ui_clear();
    // 流程画面多是全屏不透明 UI 图 / 矩形，标题与按钮文字必须叠在 UI 之上；
    // 引擎里 `set_ui_above_text(true)` 才是「文本后画、盖住 UI」的提交顺序。
    set_ui_above_text(true);
    // 流程脚本接管 Esc（返回 / 暂停菜单唤出），不让引擎快捷键直接退出。
    set_escape_exit(false);
    audio_stop_all();
    // 不再无条件重置音效开关 / 总音量：保留 Audio 启动时加载的持久化配置，
    // 由 restore_audio_settings 把引擎当前状态同步到会话并回显到设置页。
    sound_on = true;
    sw = screen_width();
    sh = screen_height();
    flow = flow_def();
    node_id = "";
    node_t = 0.0;
    scene_id = "";
    menu_sel = 0;
    menu_node = "";
    opt_sel = 0;
    opt_vals = [];
    opt_node = "";
    opt_cat = 0;
    bind_capture = "";
    pause_open = false;
    pause_sel = 0;
    // 用户保存过的显示 / 音效 / 控制设置在场景文档与脚本重建后重新生效。
    restore_settings();
    if settings_get("sound", "on") == "off" {
        sound_on = false;
    }

    let sj = scene_json();
    if !sj.contains(FLOW_SCENE) {
        // 主菜单切进了引擎场景：同一份脚本被重建，按 scene 节点挂叠加层。
        let sid = scene_node_for_scene(flow, sj);
        if sid == "" {
            log("[flow] error=no_scene_node");
            return;
        }
        scene_id = sid;
        pause_open = false;
        pause_sel = 0;
        build_scene_overlay(flow, sid);
        start_scene_audio();
        // 暂停菜单默认隐藏，场景世界保持运行；新手引导推导表默认弹出。
        set_pause_visible(false, flow.nodes[sid].next != "");
        academy_open = true;
        text_set("flow_ac_body", academy_table_text());
        set_academy_visible(true);
        log("[flow] enter " + sid + " kind=scene");
        return;
    }

    build_flow_ui(flow);
    let resumed_target = resume_target(flow);
    let target = flow.entry;
    if resumed_target != "" {
        target = resumed_target;
    }
    node_id = target;
    node_t = 0.0;
    setup_node_visuals(flow, node_id);
    let kind = flow.nodes[node_id].kind;
    let head = "[flow] enter " + node_id;
    let resumed = resumed_target != "";
    log(head + " kind=" + kind + " resumed=" + resumed.to_string());
}

fn on_update(dt) {
    sw = screen_width();
    sh = screen_height();
    node_t += dt;

    // ---------- 场景节点：引擎场景 + 可唤出的暂停菜单 + 声学材质推导表弹窗 ----------
    if scene_id != "" {
        if !pause_open && key_pressed("g") {
            academy_open = !academy_open;
            audio_play_bus("flow_click", CLICK_SFX, 0.8, false, "ui");
            log("[flow] action=academy open=" + academy_open.to_string());
        }
        if academy_open && action_pressed("confirm") {
            academy_open = false;
            audio_play_bus("flow_click", CLICK_SFX, 0.8, false, "ui");
            log("[flow] action=academy open=false");
        }
        update_scene_audio();
        let pres = update_scene(flow, scene_id, sw, sh, pause_open, pause_sel, CLICK_SFX);
        pause_open = pres[0];
        pause_sel = pres[1];
        if pause_open {
            academy_open = false;
        }
        if academy_open {
            text_set("flow_ac_body", academy_table_text());
            layout_academy(sw, sh);
        }
        set_academy_visible(academy_open);
        return;
    }
    if node_id == "" {
        return;
    }

    let n = flow.nodes[node_id];
    let k = n.kind;

    // ---------- ① 播放型节点（视频 / 图片）：交给 update_timed，返回下一节点 ----------
    if k == "video" || k == "image" {
        let target = update_timed(flow, n, sw, sh, node_t);
        if target == "" {
            return;
        }
        node_id = target;
        node_t = 0.0;
        setup_node_visuals(flow, node_id);
        log_enter(flow, node_id);
        return;
    }

    // ---------- ② 菜单节点 ----------
    if k == "menu" {
        if menu_node != node_id {
            menu_node = node_id;
            menu_sel = 0;
        }
        let res = update_menu(n, sw, sh, sound_on, CLICK_SFX, menu_sel);
        sound_on = res[0];
        let target = res[1];
        menu_sel = res[2];
        if target == "" {
            return;
        }
        if scene_command_pending() {
            return;
        }
        // 离开菜单时清掉选中记录：下次回到菜单从第 0 项（开始游戏）开始。
        menu_node = "";
        audio_play_bus("flow_click", CLICK_SFX, 0.8, false, "ui");
        log("[flow] action=start target=" + target);
        let tnode = flow.nodes[target];
        if tnode.kind == "scene" {
            scene_switch(tnode.scene);
            return;
        }
        node_id = target;
        node_t = 0.0;
        setup_node_visuals(flow, node_id);
        log_enter(flow, node_id);
        return;
    }

    // ---------- ③ 设置节点 ----------
    if k == "settings" {
        if opt_node != node_id {
            opt_node = node_id;
            opt_sel = 0;
            opt_cat = 0;
            bind_capture = "";
            opt_vals = init_option_indices(n);
        }
        if opt_vals.len() != n.options.len() {
            opt_sel = 0;
            opt_vals = init_option_indices(n);
        }
        let res = update_settings(flow, n, sw, sh, opt_sel, opt_vals, CLICK_SFX, opt_cat, bind_capture);
        opt_sel = res[0];
        opt_vals = res[1];
        let go_back = res[2];
        opt_cat = res[3];
        bind_capture = res[4];
        if !go_back {
            return;
        }
        let target = n.back;
        if target == "" {
            return;
        }
        let tnode = flow.nodes[target];
        if tnode.kind == "scene" {
            scene_switch(tnode.scene);
            return;
        }
        node_id = target;
        node_t = 0.0;
        setup_node_visuals(flow, node_id);
        log_enter(flow, node_id);
        return;
    }
}

fn log_enter(flow, id) {
    let kind = flow.nodes[id].kind;
    log("[flow] enter " + id + " kind=" + kind);
}

// 播放型节点每帧：画面推进；播完 / 跳过时返回下一节点 id（空串 = 本帧不跳）。
fn update_timed(flow, n, sw, sh, t) {
    let k = n.kind;
    layout_skip(sw, sh);

    // 视频节点：图集逐帧切 uv（行优先），音轨已在进入节点时由 setup_node_visuals 播上。
    if k == "video" {
        let v = flow.videos[n.video];
        let dim = fit_dim(sw, sh, 1.0);
        ui_set_size("flow_video", px(dim[0]), px(dim[1]));
        let fidx = t * v.fps;
        let uv = frame_uv(fidx.floor(), v.cols, v.frames);
        ui_set_uv("flow_video", uv[0], uv[1], uv[2], uv[3]);
        let fin = fade_in(t, n.fade_in);
        let fout = fade_out(t, v.duration, n.fade_out);
        ui_set_alpha("flow_video", fin * fout);
        text_set_color("flow_t_skip", 0.06, 0.06, 0.08);
        text_set_alpha("flow_t_skip", 0.60 * fade_in(t, 0.6));
        if t >= v.duration || (t > 0.3 && skip_pressed()) {
            return n.next;
        }
        return "";
    }

    // 图片节点（健康游戏忠告等）：整图淡入 → 停留 → 淡出。
    if k == "image" {
        let dim = fit_dim(sw, sh, 1.0);
        ui_set_size("flow_image", px(dim[0]), px(dim[1]));
        let fin = fade_in(t, n.fade_in);
        let fout = fade_out(t, n.duration, n.fade_out);
        ui_set_alpha("flow_image", fin * fout);
        text_set_color("flow_t_skip", 0.48, 0.50, 0.55);
        text_set_alpha("flow_t_skip", 0.55 * fade_in(t, 0.6));
        if t >= n.duration || (t > 0.2 && skip_pressed()) {
            return n.next;
        }
        return "";
    }

    ""
}
