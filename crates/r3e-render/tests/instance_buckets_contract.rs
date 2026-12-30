//! 主通道「单次遍历 + 分桶」的静态契约（扩展二十七，不需要 GPU）。
//!
//! 扩展二十七把 `prepare_instances` 从「外层遍历批次键、内层遍历全场景」改成
//! 单次遍历后分桶摊平。这个改动对外不可见、却极其容易被后续重构改回去（改回去
//! 不会报错，只是每帧白扫一遍 `键数 × 节点数`），所以在这里钉住五件事：
//!
//! 1. `prepare_instances` 里遍历场景只允许**一次**（多出来就说明又回到逐键扫描）；
//! 2. 实例经共享的 `staged_all` 收拢、桶里只存下标，剔除在前、入桶在后；
//! 3. 键登记按**段列表**判重，不能拿桶是否已存在当判据；
//! 4. 桶键带「段」标志：同一 (网格, 材质) 组合可能同时落在不透明段与半透明段，
//!    两段必须各自成桶；
//! 5. 剔除计数（视锥 / 缺包围盒）与半透明顺序没有被顺手删掉；
//! 6. 节点只进自己那一段的桶（扩展二十八）：批次键不含透明度，两段都收「所有匹配该键
//!    的节点」，会把同一份几何画两遍。
//!
//! 第 3、4 条是拿像素回归换来的教训：把「键是否首次出现」判在 `buckets` 上时，
//! 同一个网格的玻璃物件（alpha < 1）与不透明物件共用一键，半透明段的键登记不上，
//! 摊平阶段整桶 `remove` 不到 —— 玻璃面板凭空消失，实例数悄悄少几个，而画面
//! 只在面板那块区域变暗，肉眼看几乎发现不了。`visual-gpu` 严格模式就是被它弄红的。

/// 截出 `prepare_instances` 的函数体：从签名行到下一个同级 `fn` 之前。
fn prepare_instances_body() -> &'static str {
    let start = renderer_src()
        .find("fn prepare_instances")
        .expect("renderer.rs 里必须还有 prepare_instances");
    let rest = &renderer_src()[start..];
    let end = rest[1..]
        .find("\n    /// ")
        .or_else(|| rest[1..].find("\n    fn "))
        .or_else(|| rest[1..].find("\n    pub fn "))
        .expect("prepare_instances 之后应该还有别的成员函数");
    &rest[..end + 1]
}

/// 场景迭代只允许一次：两次就是退回了逐键扫描。
#[test]
fn scene_is_iterated_once() {
    let body = prepare_instances_body();
    let count = body.matches("scene.iter()").count();
    assert_eq!(
        count, 1,
        "prepare_instances 里 scene.iter() 出现 {count} 次；分桶重构要求只遍历一遍场景"
    );
}

/// 实例先收进共享容器、再按批次键把下标分进桶，最后统一摊平。
#[test]
fn instances_are_collected_into_buckets() {
    let body = prepare_instances_body();
    assert!(
        body.contains("staged_all.push(StagedInstance"),
        "实例必须收进共享的 staged_all（分桶后统一摊平）"
    );
    // 桶键的元数不做断言：S4-A 把绘制键从三元组扩到四元组（多了场景材质一维），
    // 三段化又加了 `segment` 一维。这里只认「入桶动作存在 + 排在剔除之后」。
    assert!(
        body.contains("buckets.entry(") && body.contains("Segment::Opaque"),
        "不透明段的桶丢失"
    );
    // 入桶必须在剔除之后：被视锥剔除的实例不该留下痕迹
    let cull = body.find("culled += 1").expect("视锥剔除计数丢失");
    let push = body.find("buckets.entry(").expect("分桶丢失");
    assert!(
        cull < push,
        "剔除判定必须排在入桶之前，否则被剔除的实例仍会占实例槽位"
    );
}

/// 键登记必须按段列表判重，不能看桶里有没有这个键。
///
/// 同一 (网格, 材质) 键会同时出现在不透明段与半透明段（物件颜色 alpha 不同），
/// 桶是跨段共用的，用桶判重就会把后一段的键吞掉。
#[test]
fn keys_are_registered_per_segment() {
    let body = prepare_instances_body();
    assert!(
        body.contains("if !bucket_keys.contains(&key)"),
        "键必须按所属段列表（opaque_keys / transparent_keys）判重后登记"
    );
    assert!(
        !body.contains("if !buckets.contains_key(&key)"),
        "禁止用桶是否已有该键来判断键是否需要登记：同一网格跨两段时会把半透明键吞掉"
    );
}

/// 桶键必须带段标志：两段各自成桶，摊平也按段取桶。
#[test]
fn bucket_key_carries_segment_flag() {
    let body = prepare_instances_body();
    // 三段：不透明 / BLEND / 透射，桶键带 `Segment` 判别。
    assert!(
        body.contains("buckets.entry((key.0, key.1, key.2, segment))"),
        "三段的桶入桶必须带 segment 维度，否则各段互相顶掉"
    );
    assert!(
        body.contains("buckets.remove(&(key, surface, scene_material, segment))"),
        "摊平必须按 (键, 段) 取桶，否则各段互相顶掉"
    );
    assert!(
        body.contains("Segment::Blend") && body.contains("Segment::Transmission"),
        "BLEND 与透射必须分属不同段"
    );
}

/// 批次排列：不透明键在前、半透明键在后，组内顺序仍是场景迭代序。
#[test]
fn opaque_batches_still_come_before_transparent() {
    let body = prepare_instances_body();
    let opaque = body
        .find("let opaque_key_count = opaque_keys.len();")
        .expect("不透明段起点丢失");
    let blend = body
        .find("let blend_key_count = blend_keys.len();")
        .expect("BLEND 段长度丢失");
    let extend = body
        .find("keys.extend(transparent_keys);")
        .expect("透射键拼接丢失");
    assert!(
        opaque < blend && blend < extend,
        "必须先记下不透明 / BLEND 段长度，再把透射键接在最后"
    );
}

/// 剔除统计与半透明组间排序是既有行为，重构不得顺手删。
#[test]
fn cull_stats_and_transparent_order_survive() {
    let body = prepare_instances_body();
    assert!(body.contains("culled += 1"), "视锥剔除计数丢失");
    assert!(body.contains("cull_unknown += 1"), "缺包围盒计数丢失");
    assert!(
        body.contains("pending_transparent.sort_by(|a, b| b.0.total_cmp(&a.0));"),
        "半透明组间排序（远组先画）丢失"
    );
    assert!(
        body.contains("transparency::back_to_front(&depths)"),
        "半透明组内由远及近排序丢失"
    );
}

/// 节点只进自己那一段的桶：不透明物件不进半透明段，玻璃不进不透明段。
///
/// 批次键是 `(网格, 材质)`，不含透明度；段内收的是「所有匹配该键的节点」。
/// 于是同一个网格既被不透明物件、又被玻璃物件引用时，两段各收全量 —— 一份几何
/// 两次绘制。以前这条错误被「不透明段写了深度、半透明段 depth-Less 判等失败」
/// 挡住，看起来像素正确，其实是靠绘制顺序碰巧；一旦玻璃互相重叠就会露出来。
#[test]
fn node_enters_only_its_own_segment() {
    let body = prepare_instances_body();
    let pushes: Vec<&str> = body
        .lines()
        .filter(|l| l.contains("buckets.entry(") && l.contains(".push(slot)"))
        .collect();
    assert_eq!(
        pushes.len(),
        2,
        "入桶语句应恰好两条（不透明段一条、半透明段一条），实际 {} 条",
        pushes.len()
    );
    for line in pushes {
        assert!(
            line.starts_with("                "),
            "入桶语句必须落在段分支内部（缩进 16 空格），无条件执行就是两段全收：{line}"
        );
    }
    // H1：Blend / Transmission 走深度排序段，Hair 与不透明一样写深度、直接入桶。
    let sorted_branch = body.contains("if segment != Segment::Opaque {")
        || body.contains("if matches!(segment, Segment::Blend | Segment::Transmission) {");
    assert!(
        sorted_branch && body.contains("} else if !occluded {"),
        "段分支必须是「Blend/Transmission → 分别段桶并排序；不透明/毛发且未被遮挡 → 直接入桶」"
    );
}

// M0-S1：`renderer.rs` 已拆成 `renderer/` 目录多文件，源码静态断言改为拼接整目录，
// 保持「全域可见」的原有语义。
fn renderer_src() -> &'static str {
    static SRC: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    SRC.get_or_init(|| {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("src")
            .join("renderer");
        let mut files: Vec<std::path::PathBuf> = std::fs::read_dir(&dir)
            .expect("renderer 目录必须存在")
            .map(|e| e.expect("读目录失败").path())
            .filter(|p| p.extension().map(|x| x == "rs").unwrap_or(false))
            .collect();
        files.sort();
        files
            .iter()
            .map(|p| std::fs::read_to_string(p).expect("读源文件失败"))
            .collect::<Vec<_>>()
            .join("\n")
    })
}
