use rinch::prelude::*;
use rinch_core::use_store;
use plotweb_common::RegisterRequest;

use crate::api;
use crate::components::auth_shell::AuthShell;
use crate::router;
use crate::store::{AppStore, Route};

#[component]
pub fn register_page() -> NodeHandle {
    let store = use_store::<AppStore>();
    let username = Signal::new(String::new());
    let email = Signal::new(String::new());
    let password = Signal::new(String::new());
    let password_visible = Signal::new(false);
    let confirm_password = Signal::new(String::new());
    let confirm_visible = Signal::new(false);
    let error = Signal::new(Option::<String>::None);
    let submitting = Signal::new(false);
    // The request waits for the last sign-out to be answered (`logout::when_clear_to_sign_in`).
    let finishing = Signal::new(false);

    let on_submit = move || {
        if submitting.get() {
            return;
        }
        let u = username.get();
        let e = email.get();
        let p = password.get();
        let cp = confirm_password.get();

        if u.is_empty() || e.is_empty() || p.is_empty() {
            error.set(Some("Please fill in all fields".into()));
            return;
        }
        if p != cp {
            error.set(Some("Passwords do not match".into()));
            return;
        }

        submitting.set(true);
        error.set(None);
        let req = RegisterRequest {
            username: u,
            email: e,
            password: p,
        };
        // Never beside a sign-out on the wire (in any tab): its late answer would remove
        // the new session's cookie (`logout`).
        crate::logout::when_clear_to_sign_in(store, move || finishing.set(true), move || {
            finishing.set(false);
            api::post::<_, plotweb_common::User>("/api/auth/register", &req, move |result| {
                crate::logout::sign_in_answered(store);
                match result {
                    Ok(user) => {
                        // The server keeps a registration's session as it does a remembered one's.
                        // The app itself keeps one between launches only if asked to.
                        crate::session::signed_in(store, user, cfg!(target_arch = "wasm32"));
                        router::navigate(Route::Dashboard);
                    }
                    Err(e) => {
                        error.set(Some(e.message));
                    }
                }
                submitting.set(false);
            });
        });
    };

    let go_login = move || {
        router::navigate(Route::Login);
    };

    let submit_id = __scope.register_handler(on_submit);

    let page = rsx! {
        div {
            class: "auth-page",
            AuthShell {
                title: "Create account",
                subtitle: "Start writing with PlotWeb",

                if error.get().is_some() {
                    Alert {
                        color: "red",
                        title: "Error",
                        {move || error.get().unwrap_or_default()}
                    }
                    Space { h: "md" }
                }

                TextInput {
                    label: "Username",
                    placeholder: "Choose a username",
                    value_fn: move || username.get(),
                    oninput: move |v: String| username.set(v),
                }
                Space { h: "md" }
                TextInput {
                    label: "Email",
                    placeholder: "your@email.com",
                    value_fn: move || email.get(),
                    oninput: move |v: String| email.set(v),
                }
                Space { h: "md" }
                PasswordInput {
                    label: "Password",
                    placeholder: "Choose a password",
                    value_fn: move || password.get(),
                    visible_fn: move || password_visible.get(),
                    oninput: move |v: String| password.set(v),
                    ontoggle: move || password_visible.update(|v| *v = !*v),
                }
                Space { h: "md" }
                PasswordInput {
                    label: "Confirm Password",
                    placeholder: "Repeat your password",
                    value_fn: move || confirm_password.get(),
                    visible_fn: move || confirm_visible.get(),
                    oninput: move |v: String| confirm_password.set(v),
                    ontoggle: move || confirm_visible.update(|v| *v = !*v),
                }
                Space { h: "xl" }
                if finishing.get() {
                    div {
                        id: "finishing-sign-out",
                        Button {
                            full_width: true,
                            disabled: true,
                            onclick: move || {},
                            "Finishing the last sign-out…"
                        }
                    }
                } else {
                    Button {
                        full_width: true,
                        onclick: on_submit,
                        "Create account"
                    }
                }
                Space { h: "md" }
                div {
                    class: "auth-foot",
                    Button {
                        variant: "subtle",
                        onclick: go_login,
                        "Already have an account? Sign in"
                    }
                }
            }
        }
    };
    page.set_attribute("data-onsubmit", &submit_id.0.to_string());
    page
}
