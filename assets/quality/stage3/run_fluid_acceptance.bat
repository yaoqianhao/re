@echo off
setlocal
set "EXE=E:\re\target\debug\r3e.exe"
set "DIR=E:\re\assets\quality\stage3"

echo.
echo === B13 fluid smoke - live preview (real-time flow) ===
echo.
echo [1] Programmatic heat source - warm plume, buoyancy + vorticity
echo [2] Programmatic heat source - slow motion 0.25x
echo [3] Particle source - cool smoke driven by GPU froxel particles
echo [4] Particle source - slow motion 0.25x
echo.
echo [5] Generate flow GIF (programmatic), 8 frames
echo [6] Generate flow GIF (particles), 8 frames
echo.
set /p CH=Choose 1-6: 

if "%CH%"=="1" (
  "%EXE%" "%DIR%\fx21_scene_fluid_programmatic.json" --window-size 1280x720 --run-seconds 30
) else if "%CH%"=="2" (
  "%EXE%" "%DIR%\fx21_scene_fluid_programmatic.json" --window-size 1280x720 --time-scale 0.25 --run-seconds 60
) else if "%CH%"=="3" (
  "%EXE%" "%DIR%\fx21_scene_fluid_particles.json" --particle-effect "%DIR%\fx21a_fog_gpu.ron" --particle-node energy_anchor --particle-backend wgpu --window-size 1280x720 --run-seconds 30
) else if "%CH%"=="4" (
  "%EXE%" "%DIR%\fx21_scene_fluid_particles.json" --particle-effect "%DIR%\fx21a_fog_gpu.ron" --particle-node energy_anchor --particle-backend wgpu --window-size 1280x720 --time-scale 0.25 --run-seconds 60
) else if "%CH%"=="5" (
  python "%DIR%\make_fluid_flow.py" programmatic
) else if "%CH%"=="6" (
  python "%DIR%\make_fluid_flow.py" particles
) else (
  echo invalid choice
)
endlocal
