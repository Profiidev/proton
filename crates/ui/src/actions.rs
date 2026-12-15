//! App-wide actions shared by several pages (play buttons, toasts).

use gpui_kit::{
  App,
  component::{WindowExt, notification::Notification},
};
use proton_account::{AccountsExt, store::LaunchInfo as AccountLaunchInfo};
use proton_components::widgets::form::open_destroy_dialog;
use proton_config::OfflineExt;
use proton_profiles::{ProfilesExt, config::QuickPlayInfo, store::LaunchInfo};
use serde::{Deserialize, Serialize};

/// Shows a toast in the main window
pub fn toast(note: impl Into<Notification>, cx: &mut App) {
  let note = note.into();
  // deferred: from a click or event handler the window is mid-update and a nested update fails
  cx.defer(move |cx| {
    if let Some(window) = cx.windows().into_iter().next() {
      let _ = window.update(cx, |_, window, cx| window.push_notification(note, cx));
    }
  });
}

/// Shows an error toast with the message and the error chain
pub fn toast_error(message: &str, err: &anyhow::Error, cx: &mut App) {
  tracing::error!("{message}: {err:#}");
  toast(Notification::error(format!("{message}: {err}")), cx);
}

/// A launch asked for on the command line, sent to the running app as JSON
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct LaunchRequest {
  pub profile: String,
  pub quick_play: Option<QuickPlayInfo>,
  /// Account id, the active account when `None`
  pub account: Option<String>,
}

/// Launches a profile (optionally straight into a world/server) with the active account
pub fn launch(profile: String, quick_play: Option<QuickPlayInfo>, cx: &mut App) {
  launch_request(
    LaunchRequest {
      profile,
      quick_play,
      account: None,
    },
    cx,
  );
}

pub fn launch_request(request: LaunchRequest, cx: &mut App) {
  let LaunchRequest {
    profile,
    quick_play,
    account,
  } = request;
  let missing = match account {
    Some(_) => "Account is not logged in",
    None => "No account selected",
  };
  let info = cx.accounts().launch_info(account);
  cx.spawn(async move |cx| {
    let auth = match info.await {
      Ok(Some(a)) => a,
      Ok(None) => {
        cx.update(|cx| toast(Notification::error(missing), cx));
        return;
      }
      Err(e) => {
        cx.update(|cx| toast_error("Failed to launch", &e, cx));
        return;
      }
    };
    cx.update(|cx| launch_with(auth, profile, quick_play, cx));
  })
  .detach();
}

/// Starts the game, after asking first when the token could not be refreshed. Offline it starts
/// right away: singleplayer works without a valid token.
fn launch_with(
  auth: AccountLaunchInfo,
  profile: String,
  quick_play: Option<QuickPlayInfo>,
  cx: &mut App,
) {
  let Some(err) = auth
    .refresh_error
    .clone()
    .filter(|_| !cx.offline().is_offline(cx))
  else {
    return start(auth, profile, quick_play, cx);
  };
  // deferred like `toast`, the window may be mid-update
  cx.defer(move |cx| {
    let Some(window) = cx.windows().into_iter().next() else {
      return;
    };
    let _ = window.update(cx, |_, window, cx| {
      open_destroy_dialog(
        window,
        cx,
        "Login refresh failed",
        format!("{err}. The saved token has expired, online servers will reject it."),
        "Launch anyway",
        move |_, cx| start(auth.clone(), profile.clone(), quick_play.clone(), cx),
      )
    });
  });
}

fn start(
  auth: AccountLaunchInfo,
  profile: String,
  quick_play: Option<QuickPlayInfo>,
  cx: &mut App,
) {
  let auth = LaunchInfo {
    id: auth.id,
    name: auth.name,
    access_token: auth.access_token,
  };
  let task = cx.profiles().launch(cx, profile, quick_play, auth);
  cx.spawn(async move |cx| {
    if let Err(e) = task.await {
      cx.update(|cx| toast_error("Failed to launch", &e, cx));
    }
  })
  .detach();
}

#[cfg(test)]
mod tests {
  use gpui_kit::test::TestWindowExt;
  use gpui_kit::{self as gpui, AnyWindowHandle, AppContext, IntoElement, TestAppContext, div};
  use proton_components::test_view;

  use super::*;
  use crate::pages::profiles::tests::{init_fixture, poll};

  const VANILLA: &str = "11111111-1111-4111-8111-111111111111";

  fn toasts(cx: &mut TestAppContext, handle: AnyWindowHandle) -> usize {
    cx.update_window(handle, |_, window, cx| window.notifications(cx).len())
      .unwrap()
  }

  fn open(cx: &mut TestAppContext) -> AnyWindowHandle {
    init_fixture(cx);
    test_view::open(cx, |_, _| div().into_any_element()).0
  }

  #[gpui::test]
  fn toast_without_a_window_is_dropped(cx: &mut TestAppContext) {
    // before the main window opens (startup errors), nothing to show it in
    cx.update(|cx| toast("early", cx));
    let handle = test_view::open(cx, |_, _| div().into_any_element()).0;
    cx.update(|cx| toast_error("Failed", &anyhow::anyhow!("boom"), cx));
    assert_eq!(toasts(cx, handle), 1);
  }

  #[gpui::test]
  fn toast_from_inside_a_window_callback_is_shown(cx: &mut TestAppContext) {
    let handle = open(cx);
    // like a click handler: the window is already being updated
    cx.update_window(handle, |_, _, cx| toast("inside", cx))
      .unwrap();
    assert_eq!(toasts(cx, handle), 1);
  }

  #[gpui::test]
  async fn launch_without_an_active_account_says_so(cx: &mut TestAppContext) {
    let handle = open(cx);
    let accounts = cx.update(|cx| cx.accounts().clone());
    accounts.set_active("nobody".into()).await.unwrap();
    cx.update(|cx| launch(VANILLA.into(), None, cx));
    poll(cx, |cx| {
      cx.windows()[0]
        .update(cx, |_, w, cx| w.notifications(cx).len())
        .unwrap()
        == 1
    });
    // nothing was started
    assert!(cx.update(|cx| cx.profiles().instances.read(cx).is_empty()));
    assert_eq!(toasts(cx, handle), 1);
  }

  #[gpui::test]
  fn launch_request_with_an_unknown_account_says_so(cx: &mut TestAppContext) {
    let handle = open(cx);
    let request = LaunchRequest {
      profile: VANILLA.into(),
      quick_play: None,
      account: Some("ghost".into()),
    };
    cx.update(|cx| launch_request(request, cx));
    poll(cx, |cx| {
      cx.windows()[0]
        .update(cx, |_, w, cx| w.notifications(cx).len())
        .unwrap()
        == 1
    });
    assert!(cx.update(|cx| cx.profiles().instances.read(cx).is_empty()));
    assert_eq!(toasts(cx, handle), 1);
  }

  fn stale_auth() -> AccountLaunchInfo {
    AccountLaunchInfo {
      id: "id".into(),
      name: "Steve".into(),
      access_token: "old".into(),
      refresh_error: Some("504 Gateway Timeout".into()),
    }
  }

  #[gpui::test]
  fn launch_with_an_expired_token_asks_first(cx: &mut TestAppContext) {
    let handle = open(cx);
    cx.update(|cx| launch_with(stale_auth(), "missing".into(), None, cx));
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
      window.render_frame(cx);
      assert!(window.has_active_dialog(cx));
      window.within("dialog").click("ok", cx);
    })
    .unwrap();
    // "Launch anyway" starts it, the missing profile fails with a toast
    poll(cx, |cx| {
      cx.windows()[0]
        .update(cx, |_, w, cx| w.notifications(cx).len())
        .unwrap()
        == 1
    });
  }

  #[gpui::test]
  fn launch_with_an_expired_token_offline_starts_right_away(cx: &mut TestAppContext) {
    let handle = open(cx);
    cx.update(|cx| {
      let offline = cx.offline().offline.clone();
      offline.update(cx, |o, cx| {
        *o = true;
        cx.notify();
      });
      launch_with(stale_auth(), "missing".into(), None, cx)
    });
    poll(cx, |cx| {
      cx.windows()[0]
        .update(cx, |_, w, cx| w.notifications(cx).len())
        .unwrap()
        == 1
    });
    cx.update_window(handle, |_, window, cx| {
      window.render_frame(cx);
      assert!(!window.has_active_dialog(cx));
    })
    .unwrap();
  }

  #[gpui::test]
  fn launch_of_a_missing_profile_toasts_the_error(cx: &mut TestAppContext) {
    let handle = open(cx);
    cx.update(|cx| launch("missing".into(), None, cx));
    poll(cx, |cx| {
      cx.windows()[0]
        .update(cx, |_, w, cx| w.notifications(cx).len())
        .unwrap()
        == 1
    });
    assert!(cx.update(|cx| cx.profiles().instances.read(cx).is_empty()));
    assert_eq!(toasts(cx, handle), 1);
  }
}
