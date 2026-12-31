//! The same program and scene order drive all screens and the terminal preview.
use super::motion::Motion;

macro_rules! choices {
    ($name:ident, $($variant:ident),+ $(,)?) => {
        #[derive(Clone, Copy, Debug, Default, serde::Deserialize, PartialEq, Eq)]
        #[cfg_attr(feature = "wayland", derive(clap::ValueEnum))]
        #[serde(rename_all = "lowercase")]
        #[repr(u32)]
        pub enum $name {
            #[default]
            Random,
            $($variant,)+
        }

        impl $name {
            pub const ALL: &'static [Self] = &[$(Self::$variant,)+];

            fn playlist(selection: &[Self]) -> Vec<Self> {
                let mut all = if selection.is_empty() || selection.contains(&Self::Random) {
                    Self::ALL.to_vec()
                } else {
                    selection.to_vec()
                };
                fastrand::shuffle(&mut all);
                all
            }
        }
    };
}

choices!(
    Animation,
    Saturn,
    Eclipse,
    Nebula,
    Galaxy,
    Horizon,
    Comets,
    Singularity,
    Warp,
    Aurora,
    Rain,
    Stars,
    Grid,
    Rays,
    Julia,
    Mandelbrot,
    Ship,
    Newton,
    Kaleidoscope,
    Tunnel,
    Mandelbulb,
    Menger,
    Terrain,
    Metaballs,
    Voronoi,
    Marble,
    Apollonian,
    Kleinian,
    Hyperbolic,
    Complex,
    Mandelbox,
    Kifs,
    Clifford,
    Dejong,
    Lorenz
);
choices!(
    Shader, Moonlight, Stardust, Solar, Flow, Plasma, Pulse, Sheen, Rainbow, Scanline, Chrome,
    Holo, Fire, Stripes, Marble, Lava, Gold, Glitter
);

impl Animation {
    pub(super) fn software(self) -> Self {
        match self {
            Self::Saturn
            | Self::Eclipse
            | Self::Nebula
            | Self::Galaxy
            | Self::Horizon
            | Self::Comets
            | Self::Singularity
            | Self::Clifford
            | Self::Dejong
            | Self::Lorenz => self,
            Self::Aurora | Self::Marble | Self::Terrain | Self::Metaballs => Self::Aurora,
            Self::Julia | Self::Mandelbrot | Self::Kleinian => Self::Clifford,
            Self::Apollonian | Self::Kaleidoscope | Self::Hyperbolic => Self::Dejong,
            Self::Mandelbulb | Self::Mandelbox | Self::Kifs => Self::Lorenz,
            Self::Stars | Self::Grid | Self::Rays | Self::Voronoi | Self::Newton | Self::Menger => {
                Self::Stars
            }
            Self::Rain | Self::Complex | Self::Ship => Self::Rain,
            _ => Self::Warp,
        }
    }
}

pub(crate) struct Show {
    scenes: Vec<Animation>,
    inks: Vec<Shader>,
    seed: usize,
}

#[derive(Clone, Copy)]
pub(crate) struct Frame {
    pub scene: Animation,
    pub ink: Shader,
    pub time: f32,
    pub elapsed: f32,
    pub fade: f32,
    pub ink_fade: f32,
    pub(super) motion: Motion,
}

impl Show {
    pub fn new(animation: Animation, shader: Shader) -> Self {
        Self {
            seed: Motion::seed(),
            scenes: Animation::playlist(&[animation]),
            inks: Shader::playlist(&[shader]),
        }
    }

    pub fn configured(config: &crate::Config) -> Self {
        Self {
            seed: Motion::seed(),
            scenes: Animation::playlist(&config.animation),
            inks: Shader::playlist(&config.shader),
        }
    }

    pub fn frame(&self, time: f32) -> Frame {
        const HOLD: f32 = 15.;
        let index = (time / HOLD) as usize;
        let elapsed = time % HOLD;
        let rotate = self.scenes.len() > 1;
        let cycling = rotate || self.inks.len() > 1;
        let distance = if cycling {
            elapsed.min(HOLD - elapsed)
        } else {
            time
        };
        let phase = (distance / 1.45).clamp(0., 1.);
        let transition = phase * phase * (3. - 2. * phase);
        Frame {
            scene: self.scenes[index % self.scenes.len()],
            ink: self.inks[index % self.inks.len()],
            time,
            elapsed: if rotate { elapsed } else { time },
            fade: if rotate { transition } else { 1. },
            ink_fade: transition,
            motion: Motion::new(
                self.seed,
                if cycling { index } else { 0 },
                time,
                elapsed < HOLD / 2.,
                1. - transition,
            ),
        }
    }
}

#[test]
fn no_repeats_until_each_backdrop_has_played() {
    let show = Show::new(Animation::Random, Shader::Holo);
    assert_eq!(show.scenes.len(), Animation::ALL.len());
    for &scene in Animation::ALL {
        assert_eq!(show.scenes.iter().filter(|&&s| s == scene).count(), 1);
    }
    let random = Show::new(Animation::Random, Shader::Random);
    assert_eq!(random.inks.len(), Shader::ALL.len());
    assert!(Shader::ALL.iter().all(|ink| random.inks.contains(ink)));
    assert_eq!(show.frame(17.).ink, Shader::Holo);
    assert_ne!(show.frame(13.).scene, show.frame(17.).scene);
    let pinned = Show::new(Animation::Menger, Shader::Random);
    assert_eq!(pinned.frame(15.).fade, 1.);
    assert_eq!(pinned.frame(125.).scene, Animation::Menger);
}

#[test]
fn configured_effects_rotate_independently() {
    let show = Show::configured(&crate::Config {
        animation: vec![Animation::Galaxy, Animation::Comets],
        shader: vec![Shader::Solar],
        ..Default::default()
    });
    let first = show.frame(5.);
    let second = show.frame(20.);
    assert_ne!(first.scene, second.scene);
    assert_eq!(first.scene, show.frame(35.).scene);
    for f in [first, second] {
        assert!(matches!(f.scene, Animation::Comets | Animation::Galaxy));
        assert_eq!(f.ink, Shader::Solar);
    }
}
