use std::path::Path;

use glam::Mat4;

use super::EngineApp;
use crate::particle::{ParticleBackend, ParticleInstanceId, ParticleSystem};

impl EngineApp {
    pub fn spawn_particle(
        &mut self,
        path: &Path,
        node_name: Option<&str>,
    ) -> Result<ParticleInstanceId, String> {
        self.spawn_particle_with_backend(path, node_name, ParticleBackend::Cpu)
    }

    pub fn spawn_particle_with_backend(
        &mut self,
        path: &Path,
        node_name: Option<&str>,
        backend: ParticleBackend,
    ) -> Result<ParticleInstanceId, String> {
        let scene = self.scene.borrow();
        let node = match node_name {
            Some(name) => Some(
                scene
                    .find_id(name)
                    .ok_or_else(|| format!("particle node '{name}' not found"))?,
            ),
            None => None,
        };
        self.particles
            .spawn_with_backend(path, &scene, node, Mat4::IDENTITY, backend)
    }

    pub fn particles(&self) -> &ParticleSystem {
        &self.particles
    }

    pub fn particles_mut(&mut self) -> &mut ParticleSystem {
        &mut self.particles
    }
}
