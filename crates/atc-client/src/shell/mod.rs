use gpui::{
    actions, px, size, App, AppContext, Application, Bounds, KeyBinding, TitlebarOptions,
    WindowBounds, WindowOptions,
};
use std::path::PathBuf;

use crate::core::workspace::{WorkspaceConfig, WorkspaceIntent};
use controller::WorkspaceController;

mod controller;
mod effects;

const AUTO_HOST_ENV: &str = "ATC_AUTO_HOST";
const AUTO_HOST_ENABLED: &str = "1";

actions!(
    workspace,
    [
        OpenSector,
        FitAirport,
        NextAirport,
        PreviousAirport,
        CloseWindow
    ]
);

pub fn run(
    path: Option<PathBuf>,
    scenario_path: Option<PathBuf>,
    session_log_dir: Option<PathBuf>,
) {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build();
    let http_runtime = runtime
        .as_ref()
        .map(|runtime| runtime.handle().clone())
        .map_err(ToString::to_string);

    let config = WorkspaceConfig {
        pending_scenario: scenario_path,
        session_log_dir,
        auto_host: std::env::var_os(AUTO_HOST_ENV)
            .is_some_and(|value| value == AUTO_HOST_ENABLED),
    };
    Application::new().run(move |cx: &mut App| {
        cx.bind_keys([
            KeyBinding::new("secondary-o", OpenSector, None),
            KeyBinding::new("secondary-0", FitAirport, None),
            KeyBinding::new("secondary-w", CloseWindow, None),
            KeyBinding::new("up", PreviousAirport, None),
            KeyBinding::new("down", NextAirport, None),
        ]);
        cx.on_window_closed(|cx| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();

        let bounds = Bounds::centered(None, size(px(1040.0), px(760.0)), cx);
        if let Err(error) = cx.open_window(
            WindowOptions {
                titlebar: Some(TitlebarOptions {
                    title: Some("ATC Trainer · Sector Viewer".into()),
                    ..Default::default()
                }),
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(500.0), px(360.0))),
                ..Default::default()
            },
            move |window, cx| {
                cx.new(|cx| {
                    let mut controller = WorkspaceController::new(config, http_runtime, window, cx);
                    if let Some(path) = path {
                        controller.dispatch(
                            WorkspaceIntent::StartSectorLoad(path),
                            Some(window),
                            cx,
                        );
                    }
                    controller
                })
            },
        ) {
            eprintln!("Could not open the workspace window. {error}");
            cx.quit();
        } else {
            cx.activate(true);
        }
    });
    if let Ok(runtime) = runtime {
        runtime.shutdown_background();
    }
}
