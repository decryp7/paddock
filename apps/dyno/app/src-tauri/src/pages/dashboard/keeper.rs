//! The agent keeps the arrangement of the dashboard, with Dyno's settings.

use crate::commands::Commands;
use crate::data;
use crate::dto::{CommandError, ErrorCode};
use dyno_core::protocol::Reply;
use dyno_core::widgets::wire::DashboardView;
use dyno_core::widgets::{DashboardCatalogue, DashboardWidget, DynoSurface, SurfaceEdit, SurfaceView};
use gpui::{App, Task};
use paddock_desktop::board::{Keeper, View};
use paddock_widgets::{Edit, WidgetError};

/// The arrangement as the agent has it.
pub(super) struct AtTheAgent;

impl Keeper<DashboardCatalogue> for AtTheAgent {
    fn read(&self, cx: &mut App) -> Task<Result<View<DashboardCatalogue>, WidgetError>> {
        asks(cx, |commands| commands.layout(DynoSurface::Dashboard))
    }

    fn edit(&self, edit: Edit<DashboardWidget>, revision: u64, cx: &mut App) -> Task<Result<View<DashboardCatalogue>, WidgetError>> {
        asks(cx, move |commands| {
            commands.edit_layout(SurfaceEdit::Dashboard(edit), Some(revision))
        })
    }
}

fn asks(cx: &App, ask: impl FnOnce(&Commands) -> Result<Reply, CommandError> + Send + 'static) -> Task<Result<DashboardView, WidgetError>> {
    let answer = data::command(cx, |commands| view(ask(commands)?));
    cx.foreground_executor()
        // at once: the board of the kit takes the arrangement.
        .spawn(async move { answer.await.into_result().map_err(refused) })
}

fn view(reply: Reply) -> Result<DashboardView, CommandError> {
    match reply {
        Reply::WidgetLayout(view) => match *view {
            SurfaceView::Dashboard(view) => Ok(view),
            SurfaceView::Popover(_) | SurfaceView::MenuBar(_) => Err(CommandError::internal("The agent gave another arrangement.")),
        },
        _ => Err(CommandError::internal("The agent gave an answer of another kind.")),
    }
}

/// The board takes the newest arrangement and tries once more when its own was an old one. Everything else it says.
fn refused(e: CommandError) -> WidgetError {
    match e.code {
        ErrorCode::Stale => WidgetError::Stale,
        _ => WidgetError::Invalid(e.message),
    }
}
