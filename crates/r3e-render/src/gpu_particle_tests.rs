use super::*;

// 测试按主题拆分到子模块，避免单文件超 800 行。
#[path = "gpu_particle_tests/gpu_particle_tests_g1.rs"]
mod gpu_particle_tests_g1;
#[path = "gpu_particle_tests/gpu_particle_tests_g2.rs"]
mod gpu_particle_tests_g2;
#[path = "gpu_particle_tests/gpu_particle_tests_g3.rs"]
mod gpu_particle_tests_g3;
