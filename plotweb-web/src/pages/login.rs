use rinch::prelude::*;
use rinch_core::use_store;
use plotweb_common::LoginRequest;

use crate::api;
use crate::components::auth_shell::AuthShell;
use crate::router;
use crate::store::{AppStore, Route};

#[component]
pub fn login_page() -> NodeHandle {
    let store = use_store::<AppStore>();
    let username = Signal::new(String::new());
    let password = Signal::new(String::new());
    let password_visible = Signal::new(false);
    let remember_me = Signal::new(false);
    let error = Signal::new(Option::<String>::None);
    let submitting = Signal::new(false);
    // The request waits for the last sign-out to be answered (`logout::when_clear_to_sign_in`).
    let finishing = Signal::new(false);

    let on_submit = move || {
        if submitting.get() {
            return;
        }
        let u = username.get();
        let p = password.get();
        if u.is_empty() || p.is_empty() {
            error.set(Some("Please fill in all fields".into()));
            return;
        }
        submitting.set(true);
        error.set(None);
        let req = LoginRequest {
            username: u,
            password: p,
            remember_me: remember_me.get(),
        };
        // Never beside a sign-out on the wire (in any tab): its late answer would remove
        // the new session's cookie (`logout`).
        let remember = req.remember_me;
        crate::logout::when_clear_to_sign_in(store, move || finishing.set(true), move || {
            finishing.set(false);
            api::post::<_, plotweb_common::User>("/api/auth/login", &req, move |result| {
                crate::logout::sign_in_answered(store);
                match result {
                    Ok(user) => {
                        crate::session::signed_in(store, user, remember);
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

    let go_register = move || {
        router::navigate(Route::Register);
    };

    let go_forgot = move || {
        router::navigate(Route::ForgotPassword);
    };

    let submit_id = __scope.register_handler(on_submit);

    let page = rsx! {
        div {
            class: "auth-page",
            AuthShell {
                title: "Welcome back",
                subtitle: "Sign in to your PlotWeb account",

                if store.signed_elsewhere.get() {
                    div {
                        id: "signed-elsewhere",
                        Alert {
                            color: "blue",
                            title: "Signed out in this tab",
                            "Another tab of this browser signed out, or signed in to another account. \
                             This tab let go of what it had open; what it had saved on this device \
                             is kept, and is sent once its owner signs in."
                        }
                    }
                    Space { h: "md" }
                }

                if store.logout_unconfirmed.get() {
                    div {
                        id: "logout-unconfirmed",
                        if crate::platform::is_web() {
                            Alert {
                                color: "yellow",
                                title: "Signed out on this device only",
                                "The server could not be reached, so your session there is still \
                                 open. PlotWeb keeps trying to end it while this page is open, and \
                                 again the next time it is opened in this browser; this notice goes \
                                 away once it has. Until then this browser holds the session: if you \
                                 are leaving a shared computer, clear this site's cookies first."
                            }
                        } else {
                            Alert {
                                color: "yellow",
                                title: "Signed out on this device only",
                                "The server could not be reached. This app has forgotten your \
                                 session; the server ends it when it expires."
                            }
                        }
                    }
                    Space { h: "md" }
                }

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
                    placeholder: "Your username",
                    value_fn: move || username.get(),
                    oninput: move |v: String| username.set(v),
                }
                Space { h: "md" }
                PasswordInput {
                    label: "Password",
                    placeholder: "Your password",
                    value_fn: move || password.get(),
                    visible_fn: move || password_visible.get(),
                    oninput: move |v: String| password.set(v),
                    ontoggle: move || password_visible.update(|v| *v = !*v),
                }
                Space { h: "md" }
                div {
                    class: "auth-row",
                    Checkbox {
                        label: "Remember me",
                        checked_fn: move || remember_me.get(),
                        onchange: move || remember_me.update(|v| *v = !*v),
                    }
                    span { class: "sp" }
                    Button {
                        variant: "subtle",
                        size: "xs",
                        onclick: go_forgot,
                        "Forgot password?"
                    }
                }
                Space { h: "lg" }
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
                        "Sign in"
                    }
                }
                Space { h: "md" }
                div {
                    class: "auth-foot",
                    Button {
                        variant: "subtle",
                        onclick: go_register,
                        "Don't have an account? Register"
                    }
                }
            }
        }
    };
    page.set_attribute("data-onsubmit", &submit_id.0.to_string());
    page
}
