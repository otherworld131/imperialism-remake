//! Scripted native verification of the final Council and its newspaper.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use bevy::prelude::*;
use bevy::render::view::screenshot::{Screenshot, ScreenshotCaptured};

use crate::game::commands::GameCommand;
use crate::game::resources::CurrentTurnNews;
use crate::state::{Screen, TurnPhase};

pub(crate) const SEED_ENV: &str = "COUNCIL_SMOKE_SEED";
const SCREENSHOT_ENV: &str = "COUNCIL_SMOKE_SCREENSHOT";
const TIMEOUT: Duration = Duration::from_secs(60);
const SETTLE_FRAMES: u8 = 30;

#[derive(Resource)]
pub(crate) struct CouncilSmoke {
    pub seed: String,
    path: PathBuf,
    started: Instant,
    submitted: bool,
    news_frames: u8,
}

impl CouncilSmoke {
    pub fn from_env() -> Result<Option<Self>, String> {
        Self::from_config(
            std::env::var(SEED_ENV),
            std::env::var_os(SCREENSHOT_ENV).map(PathBuf::from),
        )
    }

    fn from_config(
        seed: Result<String, std::env::VarError>,
        path: Option<PathBuf>,
    ) -> Result<Option<Self>, String> {
        if matches!(seed, Err(std::env::VarError::NotPresent)) && path.is_none() {
            return Ok(None);
        }
        let seed = seed
            .ok()
            .filter(|seed| !seed.trim().is_empty())
            .ok_or_else(|| format!("{SEED_ENV} requires a nonempty map key"))?;
        let path = path
            .filter(|path| {
                path.extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("png"))
            })
            .ok_or_else(|| format!("{SCREENSHOT_ENV} requires a .png path"))?;
        Ok(Some(Self {
            seed,
            path,
            started: Instant::now(),
            submitted: false,
            news_frames: 0,
        }))
    }
}

pub(crate) fn drive(
    mut smoke: ResMut<CouncilSmoke>,
    phase: Res<State<TurnPhase>>,
    screen: Res<State<Screen>>,
    news: Res<CurrentTurnNews>,
    mut turns: MessageWriter<GameCommand>,
    mut commands: Commands,
    mut exit: MessageWriter<AppExit>,
) {
    if smoke.started.elapsed() >= TIMEOUT {
        error!(
            "Timed out waiting for the final Council screenshot (submitted={}, screen={:?}, phase={:?}, news_frames={})",
            smoke.submitted,
            screen.get(),
            phase.get(),
            smoke.news_frames,
        );
        exit.write(AppExit::error());
        return;
    }

    if !smoke.submitted && *phase.get() == TurnPhase::Idle && *screen.get() == Screen::Map {
        smoke.submitted = true;
        turns.write(GameCommand::EndTurn);
        return;
    }

    if !smoke.submitted || *screen.get() != Screen::News || smoke.news_frames >= SETTLE_FRAMES {
        return;
    }

    if smoke.news_frames == 0
        && !news.headlines.iter().any(|headline| {
            headline.category.eq_ignore_ascii_case("politics")
                && (headline.text.contains("wins the Council of Governors")
                    || headline.text.starts_with("Council of Governors: No nation"))
        })
    {
        error!("The final Council result is missing from the newspaper");
        exit.write(AppExit::error());
        return;
    }

    smoke.news_frames += 1;
    if smoke.news_frames == SETTLE_FRAMES {
        let path = smoke.path.clone();
        commands.spawn(Screenshot::primary_window()).observe(
            move |capture: On<ScreenshotCaptured>, mut exit: MessageWriter<AppExit>| {
                let result = capture
                    .image
                    .clone()
                    .try_into_dynamic()
                    .map_err(|err| err.to_string())
                    .and_then(|image| image.to_rgb8().save(&path).map_err(|err| err.to_string()));
                if let Err(err) = result {
                    error!(
                        "Could not save Council screenshot to {}: {err}",
                        path.display()
                    );
                    exit.write(AppExit::error());
                } else {
                    info!("Saved Council screenshot to {}", path.display());
                    exit.write(AppExit::Success);
                }
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::env::VarError::NotPresent;

    #[test]
    fn smoke_requires_both_a_nonblank_seed_and_png_destination() {
        let png = || Some(PathBuf::from("council.png"));
        assert!(
            CouncilSmoke::from_config(Err(NotPresent), None)
                .unwrap()
                .is_none()
        );
        assert!(
            CouncilSmoke::from_config(Ok("seed".into()), png())
                .unwrap()
                .is_some()
        );
        assert!(CouncilSmoke::from_config(Err(NotPresent), png()).is_err());
        assert!(CouncilSmoke::from_config(Ok(" ".into()), png()).is_err());
        assert!(CouncilSmoke::from_config(Ok("seed".into()), None).is_err());
        assert!(CouncilSmoke::from_config(Ok("seed".into()), Some("council.jpg".into())).is_err());
    }
}
