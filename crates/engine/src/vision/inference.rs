use super::{
    model::{Input, MAP, Model, Options, POSE, Upload},
    pose::Detection,
    terrain::Terrain,
};
use crate::runtime::Provider;
use anyhow::{Context, Result};
use once_cell::unsync::OnceCell;
use serde::{Deserialize, Serialize};

#[derive(Default, Serialize, Deserialize)]
pub(super) struct Models {
    pub entities: String,
    pub objectives: Option<String>,
    pub terrain: Option<String>,
    pub graphs: Vec<String>,
}

#[derive(Serialize, Deserialize)]
pub(super) struct Poses {
    pub objects: Vec<Detection>,
    pub tracked: usize,
    pub complete: bool,
}

pub(super) trait Inference {
    fn sizes(&self) -> [(usize, usize); 3] {
        [POSE, POSE, MAP]
    }
    fn models(&self) -> &Models;
    fn prepare(&mut self) -> Result<()>;
    fn release(&mut self, unload: bool);
    fn pose(
        &mut self,
        images: [&Input; 2],
        threshold: f32,
        battle_only: bool,
        paired: bool,
    ) -> Result<Poses>;
    fn terrain(&mut self, image: &Input) -> Result<Terrain>;
}

pub(super) struct Native {
    options: Options,
    models: Models,
    entities: Model,
    objectives: Option<Model>,
    map: Option<Model>,
    pair: OnceCell<rayon::ThreadPool>,
    input: Vec<f32>,
    device: Option<Upload>,
    scratch: Vec<u8>,
}

impl Native {
    pub fn new(options: Options) -> Result<Self> {
        let entities = Model::load(&options, "entities")?;
        let mut models = Models {
            entities: entities.filename.clone(),
            ..Models::default()
        };
        if entities.uses_graph() {
            models.graphs.push("entities".into());
        }
        Ok(Self {
            options,
            models,
            entities,
            objectives: None,
            map: None,
            pair: OnceCell::new(),
            input: Vec::new(),
            device: None,
            scratch: Vec::new(),
        })
    }
}

impl Inference for Native {
    fn sizes(&self) -> [(usize, usize); 3] {
        [
            self.entities.size,
            self.objectives
                .as_ref()
                .map_or(self.entities.size, |m| m.size),
            self.map.as_ref().map_or(MAP, |m| m.size),
        ]
    }
    fn models(&self) -> &Models {
        &self.models
    }

    fn prepare(&mut self) -> Result<()> {
        if self.objectives.is_some() && self.map.is_some() {
            return Ok(());
        }
        let options = &self.options;
        let (objectives, terrain) = crate::runtime::load_pair(
            options.provider,
            options.threads >= 2 && !options.low_memory,
            || Model::load(options, "objectives"),
            || Model::load(options, "terrain"),
        )?;
        self.models.objectives = Some(objectives.filename.clone());
        self.models.terrain = Some(terrain.filename.clone());
        if objectives.uses_graph() {
            self.models.graphs.push("objectives".into());
        }
        self.objectives = Some(objectives);
        self.map = Some(terrain);
        Ok(())
    }

    fn release(&mut self, unload: bool) {
        if unload || self.options.low_memory || self.input.capacity() > POSE.0 * POSE.1 * 3 {
            self.input = Vec::new();
        }
        self.scratch = Vec::new();
        self.pair.take();
        if unload && self.options.provider == Provider::Cpu {
            self.objectives = None;
            self.map = None;
            self.models.objectives = None;
            self.models.terrain = None;
        }
    }

    fn pose(
        &mut self,
        [image, objective]: [&Input; 2],
        threshold: f32,
        battle_only: bool,
        paired: bool,
    ) -> Result<Poses> {
        if !battle_only {
            self.prepare()?;
        }
        let shared = std::ptr::eq(image, objective);
        let parallel = paired
            && shared
            && self.options.provider == Provider::Cpu
            && self.options.threads >= 2
            && self.objectives.is_some();
        let prepared = !self.entities.packed
            || shared && self.objectives.as_ref().is_some_and(|model| !model.packed);
        if self.options.graph {
            self.entities
                .upload(&self.options.runtime, image, &mut self.device)?;
        } else if prepared {
            image.to_rgb(&mut self.input);
        }
        let mut extra = None;
        let mut objects = if parallel {
            let pool = self.pair.get_or_try_init(|| {
                rayon::ThreadPoolBuilder::new()
                    .num_threads(1)
                    .thread_name(|_| "objectives".into())
                    .build()
            })?;
            let entities = &mut self.entities;
            let objectives = self.objectives.as_mut().unwrap();
            let input = &self.input;
            pool.in_place_scope(|scope| {
                scope.spawn(|_| {
                    extra = Some(objectives.pose(image, input, None, threshold));
                });
                entities.pose(image, input, None, threshold)
            })?
        } else {
            self.entities.pose(
                image,
                &self.input,
                self.device.as_ref().map(Upload::tensor),
                threshold,
            )?
        };
        let tracked = objects.len();
        let complete = !battle_only || objects.iter().any(|o| o.label == "player");
        if complete {
            self.prepare()?;
            let others = if let Some(output) = extra {
                output?
            } else {
                let objectives = self.objectives.as_mut().unwrap();
                if !objectives.packed && (!shared || !prepared) {
                    objective.to_rgb(&mut self.input);
                }
                objectives.pose(
                    objective,
                    &self.input,
                    self.device.as_ref().map(Upload::tensor),
                    threshold,
                )?
            };
            objects.extend(others);
        }
        Ok(Poses {
            objects,
            tracked,
            complete,
        })
    }

    fn terrain(&mut self, image: &Input) -> Result<Terrain> {
        let model = self.map.as_mut().context("Terrain model unavailable")?;
        if !model.packed {
            image.to_rgb(&mut self.input);
        }
        model.terrain(image, &self.input, &mut self.scratch)
    }
}
