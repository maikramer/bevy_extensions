//! O solver: partículas de Verlet e ligações de distância, sem ECS.
//!
//! O passo é o do Verlet Rope 4 (`VerletProcess` + `StiffRope` +
//! `CollideRope`): integra, relaxa as ligações `iterations` vezes com a
//! rigidez dada (uma ponta presa não se mexe; a outra leva a correção
//! inteira) e só depois resolve as colisões. Do Godot-Silkload vem a ligação
//! que **só puxa** ([`Link::slack_ok`]): esticada corrige, encolhida deixa —
//! o pano enruga em vez de empurrar as vizinhas.
//!
//! Diferenças do original: o amortecimento é uma fração da velocidade por
//! segundo (o `DampingFactor` do Verlet Rope multiplica o deslocamento do
//! passo, que a 60 Hz quase não amortece) e as colisões são esferas e um
//! chão por altura em vez de raios contra o mundo físico.

use bevy::math::{Vec2, Vec3};

/// Uma partícula. `pinned` = a posição é escrita por fora a cada passo.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Particle {
    pub pos: Vec3,
    pub prev: Vec3,
    pub pinned: bool,
}

impl Particle {
    pub fn at(pos: Vec3) -> Self {
        Self {
            pos,
            prev: pos,
            pinned: false,
        }
    }

    /// Velocidade do último passo (m/passo).
    pub fn displacement(&self) -> Vec3 {
        self.pos - self.prev
    }
}

/// Ligação de distância entre duas partículas.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Link {
    pub a: u32,
    pub b: u32,
    pub rest: f32,
    /// Só corrige quando estica (Silkload): encolhida, a ligação fica frouxa.
    pub slack_ok: bool,
}

/// Esfera de colisão em espaço-mundo.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sphere {
    pub center: Vec3,
    pub radius: f32,
}

/// O que um passo precisa de saber do mundo.
#[derive(Clone, Copy)]
pub struct Step<'a> {
    pub dt: f32,
    pub gravity: Vec3,
    /// Fração da velocidade perdida por segundo (0 = sem perdas).
    pub damping: f32,
    /// Quanto de cada correção se aplica por iteração (0.2–1.5, como no
    /// Verlet Rope; acima de 1 sobre-relaxa).
    pub stiffness: f32,
    pub iterations: u32,
    /// Raio da partícula (meia espessura da corda/pano) nas colisões.
    pub thickness: f32,
    /// Atrito com o chão: 0 escorrega, 1 cola.
    pub friction: f32,
    pub spheres: &'a [Sphere],
    pub ground: Option<&'a dyn Fn(f32, f32) -> Option<f32>>,
}

impl Default for Step<'_> {
    fn default() -> Self {
        Self {
            dt: 1.0 / 60.0,
            gravity: Vec3::new(0.0, -9.81, 0.0),
            damping: 0.6,
            stiffness: 0.9,
            iterations: 8,
            thickness: 0.02,
            friction: 0.6,
            spheres: &[],
            ground: None,
        }
    }
}

/// Um corpo de partículas ligadas (uma corda ou um pano).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Body {
    pub particles: Vec<Particle>,
    pub links: Vec<Link>,
}

impl Body {
    /// Liga `a` a `b` à distância actual entre elas.
    pub fn link(&mut self, a: usize, b: usize, slack_ok: bool) {
        let rest = self.particles[a].pos.distance(self.particles[b].pos);
        self.links.push(Link {
            a: a as u32,
            b: b as u32,
            rest,
            slack_ok,
        });
    }

    /// Integração de Verlet. `accel` é a aceleração extra por partícula
    /// (vento); vazio = só a gravidade.
    pub fn integrate(&mut self, dt: f32, gravity: Vec3, damping: f32, accel: &[Vec3]) {
        let keep = (1.0 - damping * dt).clamp(0.0, 1.0);
        let dt2 = dt * dt;
        for (i, p) in self.particles.iter_mut().enumerate() {
            if p.pinned {
                p.prev = p.pos;
                continue;
            }
            let extra = accel.get(i).copied().unwrap_or(Vec3::ZERO);
            let velocity = (p.pos - p.prev) * keep;
            p.prev = p.pos;
            p.pos += velocity + (gravity + extra) * dt2;
        }
    }

    /// Uma passagem por todas as ligações (`StiffRope` do Verlet Rope).
    pub fn relax(&mut self, stiffness: f32) {
        for link in &self.links {
            let (a, b) = (link.a as usize, link.b as usize);
            let (pa, pb) = (self.particles[a], self.particles[b]);
            let delta = pb.pos - pa.pos;
            let len = delta.length();
            if len < 1e-6 {
                continue;
            }
            let stretch = len - link.rest;
            if link.slack_ok && stretch <= 0.0 {
                continue;
            }
            let correction = delta / len * stretch * stiffness;
            match (pa.pinned, pb.pinned) {
                (true, true) => {}
                (true, false) => self.particles[b].pos -= correction,
                (false, true) => self.particles[a].pos += correction,
                (false, false) => {
                    self.particles[a].pos += correction * 0.5;
                    self.particles[b].pos -= correction * 0.5;
                }
            }
        }
    }

    /// Empurra as partículas soltas para fora das esferas e para cima do chão.
    pub fn collide(
        &mut self,
        spheres: &[Sphere],
        ground: Option<&dyn Fn(f32, f32) -> Option<f32>>,
        thickness: f32,
        friction: f32,
    ) {
        for p in self.particles.iter_mut().filter(|p| !p.pinned) {
            for sphere in spheres {
                let reach = sphere.radius + thickness;
                let offset = p.pos - sphere.center;
                let dist_sq = offset.length_squared();
                if dist_sq < reach * reach {
                    let normal = if dist_sq > 1e-10 {
                        offset / dist_sq.sqrt()
                    } else {
                        Vec3::Y
                    };
                    p.pos = sphere.center + normal * reach;
                }
            }
            if let Some(height) = ground.and_then(|g| g(p.pos.x, p.pos.z)) {
                let floor = height + thickness;
                if p.pos.y < floor {
                    p.pos.y = floor;
                    // Atrito: o passo horizontal seguinte encolhe.
                    let slide = Vec2::new(p.pos.x - p.prev.x, p.pos.z - p.prev.z)
                        * (1.0 - friction.clamp(0.0, 1.0));
                    p.prev.x = p.pos.x - slide.x;
                    p.prev.z = p.pos.z - slide.y;
                    p.prev.y = p.prev.y.max(floor);
                }
            }
        }
    }

    /// Um passo completo: integrar, relaxar, colidir.
    pub fn step(&mut self, step: &Step, accel: &[Vec3]) {
        self.integrate(step.dt, step.gravity, step.damping, accel);
        for _ in 0..step.iterations.max(1) {
            self.relax(step.stiffness);
        }
        self.collide(step.spheres, step.ground, step.thickness, step.friction);
    }

    /// Caixa que contém as partículas (para cortar colisores longe).
    pub fn bounds(&self) -> (Vec3, Vec3) {
        let mut lo = Vec3::splat(f32::MAX);
        let mut hi = Vec3::splat(f32::MIN);
        for p in &self.particles {
            lo = lo.min(p.pos);
            hi = hi.max(p.pos);
        }
        (lo, hi)
    }

    /// Comprimento actual ao longo das ligações (só faz sentido numa corda).
    pub fn chain_length(&self) -> f32 {
        self.particles
            .windows(2)
            .map(|w| w[0].pos.distance(w[1].pos))
            .sum()
    }
}

/// Uma corda de `segments` vãos entre `start` e `end`, com `length` de
/// comprimento total. As partículas nascem em linha recta (o Verlet Rope
/// também); a folga cai com a gravidade no pré-processamento.
pub fn rope(start: Vec3, end: Vec3, segments: usize, length: f32) -> Body {
    let segments = segments.max(2);
    let mut body = Body::default();
    let rest = length / segments as f32;
    for i in 0..=segments {
        let t = i as f32 / segments as f32;
        body.particles.push(Particle::at(start.lerp(end, t)));
    }
    for i in 0..segments {
        body.links.push(Link {
            a: i as u32,
            b: i as u32 + 1,
            rest,
            slack_ok: false,
        });
    }
    body.particles[0].pinned = true;
    body
}

/// Índice da partícula `(i, j)` numa grelha de `cols` vãos.
pub fn grid_index(cols: usize, i: usize, j: usize) -> usize {
    j * (cols + 1) + i
}

/// Posições de repouso de um pano `size` (largura, altura), no plano XY: a
/// aresta de cima em `y = 0`, centrado em X, a descer para `-y`.
pub fn cloth_rest(cols: usize, rows: usize, size: Vec2) -> Vec<Vec3> {
    let (cols, rows) = (cols.max(1), rows.max(1));
    let mut out = Vec::with_capacity((cols + 1) * (rows + 1));
    for j in 0..=rows {
        for i in 0..=cols {
            out.push(Vec3::new(
                (i as f32 / cols as f32 - 0.5) * size.x,
                -(j as f32 / rows as f32) * size.y,
                0.0,
            ));
        }
    }
    out
}

/// A grelha do pano: ligações horizontais e verticais (a malha do Silkload),
/// diagonais contra o cisalhamento e saltos de dois contra a dobra. Com
/// `bunch`, todas só puxam (o pano enruga); sem ela as estruturais empurram.
pub fn cloth(points: &[Vec3], cols: usize, rows: usize, bunch: bool) -> Body {
    let (cols, rows) = (cols.max(1), rows.max(1));
    let mut body = Body {
        particles: points.iter().copied().map(Particle::at).collect(),
        links: Vec::new(),
    };
    let at = |i, j| grid_index(cols, i, j);
    for j in 0..=rows {
        for i in 0..=cols {
            if i < cols {
                body.link(at(i, j), at(i + 1, j), bunch);
            }
            if j < rows {
                body.link(at(i, j), at(i, j + 1), bunch);
            }
            if i < cols && j < rows {
                body.link(at(i, j), at(i + 1, j + 1), true);
                body.link(at(i + 1, j), at(i, j + 1), true);
            }
            if i + 2 <= cols {
                body.link(at(i, j), at(i + 2, j), true);
            }
            if j + 2 <= rows {
                body.link(at(i, j), at(i, j + 2), true);
            }
        }
    }
    body
}

/// Os triângulos de uma grelha (dois por quadrado), no sentido que dá a
/// normal `+Z` em repouso.
pub fn grid_triangles(cols: usize, rows: usize) -> Vec<[u32; 3]> {
    let mut tris = Vec::with_capacity(cols * rows * 2);
    for j in 0..rows {
        for i in 0..cols {
            let a = grid_index(cols, i, j) as u32;
            let b = grid_index(cols, i + 1, j) as u32;
            let c = grid_index(cols, i, j + 1) as u32;
            let d = grid_index(cols, i + 1, j + 1) as u32;
            tris.push([a, c, b]);
            tris.push([b, c, d]);
        }
    }
    tris
}

/// Arrasto do vento rasante ao longo do pano (o drapejar de uma bandeira real
/// faz quase tanto arrasto como a pressão de frente: a 9 m/s ela estende-se).
const SKIN_FRICTION: f32 = 0.2;

/// Vento num pano: por triângulo, a pressão é a do vento relativo ao longo
/// da normal, ao quadrado (uma vela: de frente empurra tudo, de lado nada; a
/// brisa abana, a ventania estica). A força reparte-se pelos três vértices e
/// divide-se pela área de cada partícula, para a aceleração não depender da
/// resolução da grelha. `coef` ≈ 1: a 8 m/s de frente, ~1 g.
pub fn aero_accel(
    body: &Body,
    tris: &[[u32; 3]],
    wind: Vec3,
    dt: f32,
    coef: f32,
    out: &mut Vec<Vec3>,
) {
    out.clear();
    out.resize(body.particles.len(), Vec3::ZERO);
    if coef == 0.0 || dt <= 0.0 {
        return;
    }
    let mut share = vec![0.0f32; body.particles.len()];
    for tri in tris {
        let [a, b, c] = tri.map(|i| body.particles[i as usize]);
        let cross = (b.pos - a.pos).cross(c.pos - a.pos);
        let twice_area = cross.length();
        if twice_area < 1e-8 {
            continue;
        }
        let normal = cross / twice_area;
        let velocity = (a.displacement() + b.displacement() + c.displacement()) / (3.0 * dt);
        let relative = wind - velocity;
        let along = normal.dot(relative);
        // Atrito de pele: o vento que corre ao longo do pano também o arrasta
        // (sem isto uma bandeira de cutelo ao vento nunca se estendia).
        let skin = (relative - normal * along) * relative.length() * SKIN_FRICTION;
        let third = twice_area / 6.0;
        let push = (normal * (along * along.abs() * 0.15) + skin) * coef * third;
        for i in tri {
            out[*i as usize] += push;
            share[*i as usize] += third;
        }
    }
    for (a, s) in out.iter_mut().zip(share) {
        if s > 0.0 {
            *a /= s;
        }
    }
}

/// Vento numa corda: arrasto para a velocidade do vento (`coef` por segundo).
pub fn drag_accel(body: &Body, wind: Vec3, dt: f32, coef: f32, out: &mut Vec<Vec3>) {
    out.clear();
    out.resize(body.particles.len(), Vec3::ZERO);
    if coef == 0.0 || dt <= 0.0 {
        return;
    }
    for (p, a) in body.particles.iter().zip(out.iter_mut()) {
        *a = (wind - p.displacement() / dt) * coef;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settle(body: &mut Body, step: &Step, frames: usize) {
        for _ in 0..frames {
            body.step(step, &[]);
        }
    }

    #[test]
    fn a_hanging_rope_keeps_its_length_and_sags() {
        let start = Vec3::new(0.0, 2.0, 0.0);
        let end = Vec3::new(2.0, 2.0, 0.0);
        let mut body = rope(start, end, 12, 2.4);
        let last = body.particles.len() - 1;
        body.particles[last].pinned = true;
        settle(&mut body, &Step::default(), 300);
        let length = body.chain_length();
        assert!((length - 2.4).abs() < 0.05, "comprimento {length}");
        let middle = body.particles[6].pos;
        assert!(middle.y < 1.6, "a corda não desceu: {middle}");
        assert_eq!(body.particles[0].pos, start);
        assert_eq!(body.particles[last].pos, end);
    }

    #[test]
    fn a_free_end_hangs_straight_down() {
        let mut body = rope(Vec3::ZERO, Vec3::new(1.0, 0.0, 0.0), 10, 1.0);
        settle(&mut body, &Step::default(), 600);
        let tip = body.particles.last().unwrap().pos;
        assert!(
            tip.x.abs() < 0.05 && (tip.y + 1.0).abs() < 0.05,
            "ponta em {tip}"
        );
    }

    #[test]
    fn spheres_and_ground_push_particles_out() {
        let mut body = rope(Vec3::new(-1.0, 0.5, 0.0), Vec3::new(1.0, 0.5, 0.0), 10, 3.0);
        let last = body.particles.len() - 1;
        body.particles[last].pinned = true;
        let sphere = [Sphere {
            center: Vec3::new(0.0, 0.2, 0.0),
            radius: 0.15,
        }];
        let ground = |_: f32, _: f32| Some(0.0);
        let step = Step {
            spheres: &sphere,
            ground: Some(&ground),
            ..Step::default()
        };
        settle(&mut body, &step, 300);
        for p in &body.particles {
            assert!(p.pos.y >= 0.02 - 1e-4, "abaixo do chão: {}", p.pos);
            assert!(
                p.pos.distance(sphere[0].center) >= 0.17 - 1e-3,
                "dentro da esfera: {}",
                p.pos
            );
        }
    }

    #[test]
    fn a_banner_hangs_below_its_pole_and_the_wind_lifts_it() {
        let rest = cloth_rest(6, 8, Vec2::new(1.0, 1.4));
        let mut body = cloth(&rest, 6, 8, true);
        for i in 0..=6 {
            body.particles[grid_index(6, i, 0)].pinned = true;
        }
        let tris = grid_triangles(6, 8);
        let step = Step::default();
        settle(&mut body, &step, 240);
        let bottom = body.particles[grid_index(6, 3, 8)].pos;
        assert!(
            (bottom.y + 1.4).abs() < 0.08 && bottom.z.abs() < 0.05,
            "sem vento: {bottom}"
        );

        // Vento a soprar em +Z: o pano sobe e afasta-se do mastro.
        let mut accel = Vec::new();
        for _ in 0..600 {
            aero_accel(
                &body,
                &tris,
                Vec3::new(0.0, 0.0, 8.0),
                step.dt,
                1.2,
                &mut accel,
            );
            body.step(&step, &accel);
        }
        let blown = body.particles[grid_index(6, 3, 8)].pos;
        assert!(blown.z > 0.3, "o vento não empurrou: {blown}");
        assert!(blown.y > bottom.y, "o vento não levantou: {blown}");
        for i in 0..=6 {
            assert_eq!(
                body.particles[grid_index(6, i, 0)].pos,
                rest[grid_index(6, i, 0)]
            );
        }
    }

    #[test]
    fn a_flag_streams_in_a_wind_along_its_plane() {
        // Bandeira presa ao mastro pela aresta esquerda, vento a correr na
        // direção do pano (o pior caso: de cutelo, a pressão é zero).
        let size = Vec2::new(1.5, 1.0);
        let rest = cloth_rest(10, 6, size);
        let mut body = cloth(&rest, 10, 6, true);
        for j in 0..=6 {
            body.particles[grid_index(10, 0, j)].pinned = true;
        }
        let tris = grid_triangles(10, 6);
        let step = Step::default();
        let mut accel = Vec::new();
        for _ in 0..900 {
            aero_accel(
                &body,
                &tris,
                Vec3::new(9.0, 0.0, 0.0),
                step.dt,
                1.1,
                &mut accel,
            );
            body.step(&step, &accel);
        }
        let tip = body.particles[grid_index(10, 10, 3)].pos;
        let mast = rest[grid_index(10, 0, 3)];
        assert!(
            tip.x - mast.x > 0.8,
            "a bandeira não se estendeu: ponta {tip}, mastro {mast}"
        );
    }

    #[test]
    fn slack_links_let_the_cloth_bunch() {
        let mut body = Body::default();
        body.particles.push(Particle::at(Vec3::ZERO));
        body.particles.push(Particle::at(Vec3::X));
        body.link(0, 1, true);
        body.particles[1].pos = Vec3::X * 0.5;
        body.relax(1.0);
        assert_eq!(
            body.particles[1].pos,
            Vec3::X * 0.5,
            "encolhida não empurra"
        );
        body.particles[1].pos = Vec3::X * 2.0;
        body.relax(1.0);
        assert!((body.particles[0].pos.distance(body.particles[1].pos) - 1.0).abs() < 1e-5);
    }
}
