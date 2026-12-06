"""B13 流体烟雾动态验收：拍帧序列并生成可播放的 HTML 动画。

零第三方依赖：只用标准库 subprocess / base64 / pathlib。
引擎逐帧模拟，因此每一帧都是真实 NS 求解结果，不是插值。

用法：
    python make_fluid_flow.py programmatic
    python make_fluid_flow.py particles

产物：
    fluid_programmatic_flow.html / fluid_particles_flow.html
    _flow_frames/<mode>/fXXXX.png  逐帧原始 PNG
"""
import base64
import os
import subprocess
import sys

DIR = r"E:\re\assets\quality\stage3"
EXE = r"E:\re\target\debug\r3e.exe"

CONFIG = {
    "programmatic": {
        "scene": "fx21_scene_fluid_programmatic.json",
        # 烟在约 30 帧后进入视觉稳态，采样生长期才能看到上升/扩散
        "frames": [2, 4, 6, 9, 12, 16, 22, 30],
        "out": "fluid_programmatic_flow.html",
        "extra": [],
    },
    "particles": {
        "scene": "fx21_scene_fluid_particles.json",
        "frames": [90, 150, 210, 270, 330, 390, 450, 510],
        "out": "fluid_particles_flow.html",
        "extra": [
            "--particle-effect", os.path.join(DIR, "fx21a_fog_gpu.ron"),
            "--particle-node", "energy_anchor",
            "--particle-backend", "wgpu",
        ],
    },
}

HTML = """<!doctype html>
<html lang="zh-CN">
<head>
<meta charset="utf-8">
<title>{title}</title>
<style>
  body {{ margin:0; background:#111; color:#eee; font:14px/1.5 system-ui,sans-serif; }}
  .wrap {{ max-width:960px; margin:0 auto; padding:12px; }}
  .stage {{ position:relative; width:960px; height:540px; background:#000; }}
  .stage img {{ position:absolute; inset:0; width:960px; height:540px; display:none; }}
  .stage img.on {{ display:block; }}
  .bar {{ display:flex; gap:10px; align-items:center; margin-top:10px; }}
  button {{ background:#2a2a2a; color:#eee; border:1px solid #555; border-radius:4px;
            padding:6px 12px; cursor:pointer; }}
  button:hover {{ background:#3a3a3a; }}
  input[type=range] {{ flex:1; }}
  .tag {{ min-width:96px; text-align:right; color:#9cf; }}
</style>
</head>
<body>
<div class="wrap">
  <div class="stage">{imgs}</div>
  <div class="bar">
    <button id="play">暂停</button>
    <button id="prev">上一帧</button>
    <button id="next">下一帧</button>
    <input id="seek" type="range" min="0" max="{last}" value="0">
    <span class="tag" id="tag"></span>
  </div>
  <p style="color:#888">每一帧由引擎真实模拟到对应帧号后截屏；NS 求解器逐帧推进，非插值。</p>
</div>
<script>
  const frames = {frames};
  const imgs = [...document.querySelectorAll('.stage img')];
  const tag = document.getElementById('tag');
  const seek = document.getElementById('seek');
  let i = 0, playing = true;
  const timer = 140;
  function show(n) {{
    i = (n + imgs.length) % imgs.length;
    imgs.forEach((im,k)=>im.classList.toggle('on', k===i));
    tag.textContent = 'frame ' + frames[i];
    seek.value = i;
  }}
  setInterval(()=>{{ if(playing) show(i+1); }}, timer);
  document.getElementById('play').onclick = e => {{
    playing = !playing; e.target.textContent = playing ? '暂停' : '播放';
  }};
  document.getElementById('prev').onclick = ()=>{{ show(i-1); }};
  document.getElementById('next').onclick = ()=>{{ show(i+1); }};
  seek.oninput = e => show(parseInt(e.target.value));
  show(0);
</script>
</body>
</html>
"""


def main() -> int:
    mode = sys.argv[1] if len(sys.argv) > 1 else "programmatic"
    if mode not in CONFIG:
        print(f"unknown mode: {mode}; choose from {list(CONFIG)}")
        return 2
    cfg = CONFIG[mode]
    scene = os.path.join(DIR, cfg["scene"])
    tmp = os.path.join(DIR, "_flow_frames", mode)
    os.makedirs(tmp, exist_ok=True)

    frames, sources = [], []
    for n in cfg["frames"]:
        out = os.path.join(tmp, f"f{n:04d}.png")
        cmd = [EXE, scene, "--window-size", "960x540",
               "--capture-frame", out, "--capture-after", str(n)] + cfg["extra"]
        print("capturing frame", n, flush=True)
        subprocess.run(cmd, check=True, stdout=subprocess.DEVNULL,
                       stderr=subprocess.DEVNULL)
        with open(out, "rb") as f:
            b64 = base64.b64encode(f.read()).decode("ascii")
        frames.append(n)
        sources.append(f'<img class="on" src="data:image/png;base64,{b64}">')

    title = "B13 程序化热源烟雾" if mode == "programmatic" else "B13 粒子源烟雾"
    html = HTML.format(title=title, imgs="".join(sources),
                       last=len(frames) - 1, frames=repr(frames))
    out_html = os.path.join(DIR, cfg["out"])
    with open(out_html, "w", encoding="utf-8") as f:
        f.write(html)
    print("wrote", out_html)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
