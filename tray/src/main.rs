#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

#[cfg(target_os = "windows")]
mod clipboard;
#[cfg(target_os = "windows")]
mod conflict_removal;
#[cfg(any(target_os = "windows", test))]
mod conflicts;
mod daemon;
#[cfg(target_os = "windows")]
mod dialog;
mod excluded_menu;
mod icon;
#[cfg(target_os = "windows")]
mod prompts;
#[cfg(target_os = "windows")]
mod single_instance;
#[cfg(target_os = "windows")]
mod update_notice;

use std::time::{Duration, Instant};

use tao::event::StartCause;
use tao::event_loop::{ControlFlow, EventLoop};
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{TrayIcon, TrayIconBuilder};

use crate::daemon::{DaemonController, Protection, UpdateCheck};
use crate::excluded_menu::ExcludedMenu;
use crate::icon::TrayIcons;

#[cfg(target_os = "windows")]
const CHECK_SITE_LABEL: &str = "Check Copied Site";
const REPORT_LABEL: &str = "Report a Problem";

/// A report the user is still deciding about.
#[cfg(target_os = "windows")]
struct PendingReport {
    answer: std::sync::mpsc::Receiver<prompts::ReportChoice>,
    report: String,
}

/// A report on its way to the developer.
#[cfg(target_os = "windows")]
struct SentReport {
    result: std::sync::mpsc::Receiver<Result<String, String>>,
    report: String,
}

const RESTART_DELAY: Duration = Duration::from_secs(2);
const MIN_RESTART_INTERVAL: Duration = Duration::from_secs(60);

fn main() {
    // Started once at login by viadns itself after a shutdown it could not clean up.
    #[cfg(target_os = "windows")]
    if std::env::args().any(|a| a == "--recover") {
        if let Ok(controller) = DaemonController::new() {
            controller.recover();
        }
        return;
    }

    // Started by the running tray, after the user agreed to remove other bypass programs.
    #[cfg(target_os = "windows")]
    if std::env::args().any(|a| a == conflict_removal::REMOVE_FLAG) {
        conflict_removal::remove_all();
        return;
    }

    #[cfg(target_os = "windows")]
    if !single_instance::acquire() {
        return;
    }
    #[cfg(target_os = "windows")]
    update_notice::show_if_updated();

    #[cfg(target_os = "linux")]
    gtk::init().expect("failed to initialize GTK");

    let icons = TrayIcons::load().expect("failed to load tray icons");
    let mut controller = DaemonController::new().expect("failed to locate viadns binary");
    controller.global_bypass = !std::env::args().any(|a| a == "--selective");
    let autostart = std::env::args().any(|a| a == "--autostart");

    let menu = Menu::new();
    let status_item = MenuItem::new("viadns — Stopped", false, None);
    let toggle_item = MenuItem::new("Start", true, None);
    let bypass_all_item =
        CheckMenuItem::new("Global DPI Bypass", true, controller.global_bypass, None);
    let autostart_item = CheckMenuItem::new(
        "Auto-start at Login",
        true,
        controller.is_service_installed(),
        None,
    );
    #[cfg(target_os = "windows")]
    let check_item = MenuItem::new(CHECK_SITE_LABEL, true, None);
    let doctor_item = MenuItem::new("Run Doctor", true, None);
    let report_item = MenuItem::new(REPORT_LABEL, true, None);
    let star_item = MenuItem::new("Star on GitHub", true, None);
    let mut excluded_menu = ExcludedMenu::new(&controller);
    let update_item = MenuItem::new("Check for Updates", true, None);
    let restore_item = MenuItem::new("Restore System Proxy", true, None);
    let quit_item = MenuItem::new("Quit", true, None);

    menu.append(&status_item).expect("append status");
    menu.append(&PredefinedMenuItem::separator())
        .expect("append sep");
    menu.append(&toggle_item).expect("append toggle");
    menu.append(&bypass_all_item).expect("append bypass");
    menu.append(&excluded_menu.submenu)
        .expect("append excluded");
    menu.append(&autostart_item).expect("append autostart");
    menu.append(&PredefinedMenuItem::separator())
        .expect("append sep");
    #[cfg(target_os = "windows")]
    menu.append(&check_item).expect("append check");
    menu.append(&doctor_item).expect("append doctor");
    menu.append(&report_item).expect("append report");
    menu.append(&update_item).expect("append update");
    menu.append(&restore_item).expect("append restore");
    menu.append(&star_item).expect("append star");
    menu.append(&PredefinedMenuItem::separator())
        .expect("append sep");
    menu.append(&quit_item).expect("append quit");

    let tray = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_tooltip("viadns — Stopped")
        .with_icon(icons.inactive.clone())
        .build()
        .expect("failed to create tray icon");

    let menu_rx = MenuEvent::receiver();
    let event_loop = EventLoop::new();
    let mut was_running = false;
    let mut last_poll = Instant::now();
    // Set once the check for the current viadns process has started.
    let mut is_verified = false;
    let mut protection_rx: Option<std::sync::mpsc::Receiver<Protection>> = None;
    let mut restart_at: Option<Instant> = None;
    let mut last_restart: Option<Instant> = None;
    let mut update_rx = Some(controller.spawn_update_check(true));
    let mut update_requested = false;
    let mut update_available: Option<String> = None;
    #[cfg(target_os = "windows")]
    let mut quit_answer: Option<std::sync::mpsc::Receiver<bool>> = None;
    #[cfg(target_os = "windows")]
    let mut update_answer: Option<std::sync::mpsc::Receiver<bool>> = None;
    // Go into a problem report.
    let mut last_error: Option<String> = None;
    let mut report_ready: Option<std::sync::mpsc::Receiver<Result<String, String>>> = None;
    #[cfg(target_os = "windows")]
    let mut last_site_check: Option<String> = None;
    #[cfg(target_os = "windows")]
    let mut report_answer: Option<PendingReport> = None;
    #[cfg(target_os = "windows")]
    let mut sent_report: Option<SentReport> = None;
    #[cfg(target_os = "windows")]
    let mut site_result: Option<std::sync::mpsc::Receiver<Option<String>>> = None;
    #[cfg(target_os = "windows")]
    let mut star_answer: Option<std::sync::mpsc::Receiver<bool>> = None;
    // Looked for once, so choosing Not Now stays quiet until ViaDNS is opened again.
    #[cfg(target_os = "windows")]
    let mut has_looked_for_conflicts = false;
    #[cfg(target_os = "windows")]
    let mut conflicts_found: Option<std::sync::mpsc::Receiver<Vec<&'static str>>> = None;
    #[cfg(target_os = "windows")]
    let mut conflicts_answer: Option<(Vec<&'static str>, std::sync::mpsc::Receiver<bool>)> = None;
    #[cfg(target_os = "windows")]
    let mut conflicts_result: Option<std::sync::mpsc::Receiver<String>> = None;
    // Asked once per version, so choosing No stays quiet until ViaDNS is opened again.
    #[cfg(target_os = "windows")]
    let mut asked_version: Option<String> = None;

    let toggle_id = toggle_item.id().clone();
    let bypass_id = bypass_all_item.id().clone();
    let autostart_id = autostart_item.id().clone();
    let doctor_id = doctor_item.id().clone();
    let update_id = update_item.id().clone();
    let restore_id = restore_item.id().clone();
    let quit_id = quit_item.id().clone();

    event_loop.run(move |event, _, control_flow| {
        // Closing the loop still delivers a few events, after viadns was already shut down.
        if matches!(control_flow, ControlFlow::ExitWithCode(_)) {
            return;
        }
        let mut install_update = false;

        #[cfg(target_os = "linux")]
        while gtk::events_pending() {
            gtk::main_iteration_do(false);
        }

        if let tao::event::Event::NewEvents(StartCause::Init) = event {
            controller.recover();
            let result = if autostart {
                controller.start()
            } else {
                Ok(())
            };
            was_running = controller.is_running();
            sync_ui(was_running, &tray, &icons, &status_item, &toggle_item);
            if let Err(err) = result {
                show_error(&err, &tray, &status_item);
            }
        }

        while let Ok(menu_event) = menu_rx.try_recv() {
            restart_at = None;
            if let Some(site) = excluded_menu.site(&menu_event.id) {
                let _ = controller.change_excluded_site("remove", site);
                excluded_menu.refresh(&controller);
                continue;
            }
            #[cfg(target_os = "windows")]
            if menu_event.id == *excluded_menu.add_item.id() {
                let copied = clipboard::read_text().unwrap_or_default();
                match controller.change_excluded_site("add", copied.trim()) {
                    Ok(site) => prompts::notify(format!(
                        "ViaDNS now leaves {site} alone.\n\nReload the site to apply this. \
                         To undo it, choose Remove {site} in the same menu."
                    )),
                    Err(_) => prompts::notify(
                        "Copy the address of the site first, then choose Exclude Copied Site again.",
                    ),
                }
                excluded_menu.refresh(&controller);
                continue;
            }
            if menu_event.id == *star_item.id() {
                let _ = controller.open_star_page();
                continue;
            }
            if menu_event.id == *report_item.id() {
                let details = last_error
                    .as_ref()
                    .map(|err| format!("Last error: {err}"))
                    .unwrap_or_default();
                #[cfg(target_os = "windows")]
                let details = match &last_site_check {
                    Some(check) => format!("{details}\n\nLast site check: {check}"),
                    None => details,
                };
                report_item.set_enabled(false);
                report_item.set_text("Preparing the Report…");
                report_ready = Some(controller.spawn_report(details));
                continue;
            }
            #[cfg(target_os = "windows")]
            if menu_event.id == *check_item.id() {
                check_item.set_enabled(false);
                check_item.set_text("Checking…");
                let copied = clipboard::read_text().unwrap_or_default();
                site_result = Some(controller.spawn_site_check(copied));
                continue;
            }
            if menu_event.id == toggle_id {
                let result = if controller.is_running() {
                    controller.stop();
                    Ok(())
                } else {
                    // The tray can stay open for weeks, so the check at launch is not enough.
                    if update_available.is_none() && update_rx.is_none() {
                        update_rx = Some(controller.spawn_update_check(true));
                    }
                    controller.start()
                };
                is_verified = false;
                was_running = controller.is_running();
                sync_ui(was_running, &tray, &icons, &status_item, &toggle_item);
                if let Err(err) = result {
                    show_error(&err, &tray, &status_item);
                }
            } else if menu_event.id == bypass_id {
                controller.global_bypass = bypass_all_item.is_checked();
                if controller.is_running() {
                    controller.shut_down();
                    let _ = controller.start();
                }
                is_verified = false;
                let running = controller.is_running();
                was_running = running;
                sync_ui(running, &tray, &icons, &status_item, &toggle_item);
            } else if menu_event.id == autostart_id {
                let want = autostart_item.is_checked();
                if controller.set_service_installed(want).is_err() {
                    autostart_item.set_checked(controller.is_service_installed());
                }
            } else if menu_event.id == doctor_id {
                let _ = controller.run_doctor_to_file();
            } else if menu_event.id == update_id {
                if update_available.is_some() {
                    install_update = true;
                } else {
                    update_item.set_text("Checking…");
                    update_requested = true;
                    update_rx = Some(controller.spawn_update_check(false));
                }
            } else if menu_event.id == restore_id {
                if controller.is_running() {
                    controller.stop();
                }
                let _ = controller.restore_proxy();
                was_running = false;
                sync_ui(false, &tray, &icons, &status_item, &toggle_item);
            } else if menu_event.id == quit_id {
                #[cfg(target_os = "windows")]
                if controller.has_process() {
                    quit_answer.get_or_insert_with(prompts::ask_quit);
                    continue;
                }
                controller.shut_down();
                *control_flow = ControlFlow::Exit;
                return;
            }
        }

        #[cfg(target_os = "windows")]
        if let Some(Ok(confirmed)) = quit_answer.as_ref().map(|answer| answer.try_recv()) {
            quit_answer = None;
            if confirmed {
                controller.shut_down();
                *control_flow = ControlFlow::Exit;
                return;
            }
        }

        #[cfg(target_os = "windows")]
        if let Some(Ok(result)) = site_result.as_ref().map(|result| result.try_recv()) {
            site_result = None;
            check_item.set_text(CHECK_SITE_LABEL);
            check_item.set_enabled(true);
            if result.is_some() {
                last_site_check.clone_from(&result);
            }
            prompts::notify(result.unwrap_or_else(|| {
                "Copy the address of the site first, then choose Check Copied Site again."
                    .to_string()
            }));
        }

        if let Some(rx) = update_rx.as_ref() {
            if let Ok(result) = rx.try_recv() {
                update_rx = None;
                let requested = std::mem::take(&mut update_requested);
                match result {
                    UpdateCheck::Available(ver) => {
                        update_item.set_text(format!("Update Available (v{ver})"));
                        let _ = tray.set_tooltip(Some(format!("viadns — Update v{ver} available")));
                        #[cfg(target_os = "windows")]
                        if asked_version.as_ref() != Some(&ver) {
                            asked_version = Some(ver.clone());
                            update_answer = Some(prompts::ask_update(&ver));
                        }
                        update_available = Some(ver);
                    }
                    UpdateCheck::UpToDate | UpdateCheck::Failed if !requested => {
                        update_item.set_text("Check for Updates");
                    }
                    UpdateCheck::UpToDate => report_update_check(
                        "No update available",
                        concat!(
                            "You already have the latest version (v",
                            env!("CARGO_PKG_VERSION"),
                            ")."
                        ),
                        &update_item,
                    ),
                    UpdateCheck::Failed => report_update_check(
                        "Could not check for updates",
                        "Check your internet connection and try again.",
                        &update_item,
                    ),
                }
            }
        }

        if let Some(Ok(result)) = report_ready.as_ref().map(|result| result.try_recv()) {
            report_ready = None;
            report_item.set_text(REPORT_LABEL);
            report_item.set_enabled(true);
            #[cfg(target_os = "windows")]
            match result {
                Ok(report) => {
                    report_answer = Some(PendingReport {
                        answer: prompts::ask_report(&report),
                        report,
                    });
                }
                Err(err) => prompts::notify(err),
            }
            #[cfg(not(target_os = "windows"))]
            if let Err(err) = result {
                show_error(&err, &tray, &status_item);
            }
        }

        #[cfg(target_os = "windows")]
        if let Some(pending) = report_answer.take() {
            match pending.answer.try_recv() {
                Ok(prompts::ReportChoice::Send) => {
                    sent_report = Some(SentReport {
                        result: controller.spawn_send_report(pending.report.clone()),
                        report: pending.report,
                    });
                }
                Ok(prompts::ReportChoice::Copy) => {
                    prompts::notify(match clipboard::write_text(&pending.report) {
                        Ok(()) => "The report was copied. Paste it wherever you want to send it."
                            .to_string(),
                        Err(err) => format!("The report could not be copied: {err}"),
                    });
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => report_answer = Some(pending),
                Ok(prompts::ReportChoice::Cancel) | Err(_) => {}
            }
        }

        #[cfg(target_os = "windows")]
        if let Some(sent) = sent_report.take() {
            match sent.result.try_recv() {
                Ok(Ok(_)) => prompts::notify("Thank you! The report was sent."),
                Ok(Err(err)) => {
                    let mut text = format!("The report was not sent: {err}");
                    if clipboard::write_text(&sent.report).is_ok() {
                        text.push_str(
                            "\n\nIt was copied instead, so you can send it to someone yourself.",
                        );
                    }
                    prompts::notify(text);
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => sent_report = Some(sent),
                Err(_) => {}
            }
        }

        #[cfg(target_os = "windows")]
        if let Some(Ok(accepted)) = update_answer.as_ref().map(|answer| answer.try_recv()) {
            update_answer = None;
            install_update |= accepted;
        }

        if let (true, Some(ver)) = (install_update, &update_available) {
            update_item.set_text("Updating…");
            match controller.install_update_and_relaunch() {
                Ok(()) => {
                    *control_flow = ControlFlow::Exit;
                    return;
                }
                Err(err) => {
                    is_verified = false;
                    was_running = controller.is_running();
                    sync_ui(was_running, &tray, &icons, &status_item, &toggle_item);
                    show_error(&err, &tray, &status_item);
                    update_item.set_text(format!("Update Available (v{ver})"));
                    #[cfg(target_os = "windows")]
                    prompts::notify(format!(
                        "ViaDNS could not be updated. You can try again from the tray menu.\n\n{err}"
                    ));
                }
            }
        }

        if last_poll.elapsed() >= Duration::from_millis(500) {
            last_poll = Instant::now();
            let running = controller.is_running();
            if !running {
                is_verified = false;
                protection_rx = None;
            } else if !is_verified {
                is_verified = true;
                protection_rx = Some(controller.spawn_verify());
                #[cfg(target_os = "windows")]
                if !std::mem::replace(&mut has_looked_for_conflicts, true) {
                    conflicts_found = Some(conflict_removal::spawn_find());
                }
            }
            if running != was_running {
                was_running = running;
                sync_ui(running, &tray, &icons, &status_item, &toggle_item);
                if !running {
                    let reason = controller.exit_reason();
                    last_error = Some(format!("viadns stopped unexpectedly: {reason}"));
                    controller.recover();
                    // Restart once on its own, but do not loop if viadns keeps dying.
                    if last_restart.is_none_or(|at| at.elapsed() >= MIN_RESTART_INTERVAL) {
                        restart_at = Some(Instant::now() + RESTART_DELAY);
                        status_item.set_text("viadns — Restarting…");
                    } else {
                        show_error(
                            &format!("Stopped unexpectedly: {reason}"),
                            &tray,
                            &status_item,
                        );
                        #[cfg(target_os = "windows")]
                        prompts::notify(format!(
                            "ViaDNS stopped unexpectedly.\n\nReason: {reason}"
                        ));
                    }
                }
            }
        }

        #[cfg(target_os = "windows")]
        if let Some(Ok(names)) = conflicts_found.as_ref().map(|found| found.try_recv()) {
            conflicts_found = None;
            if !names.is_empty() {
                let answer = prompts::ask_remove_conflicts(&names);
                conflicts_answer = Some((names, answer));
            }
        }
        #[cfg(target_os = "windows")]
        if let Some((names, answer)) = conflicts_answer.take() {
            match answer.try_recv() {
                Ok(true) => {
                    status_item.set_text("viadns — Removing other programs…");
                    conflicts_result = Some(conflict_removal::spawn_remove(names));
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    conflicts_answer = Some((names, answer));
                }
                Ok(false) | Err(_) => {}
            }
        }
        #[cfg(target_os = "windows")]
        if let Some(Ok(message)) = conflicts_result.as_ref().map(|result| result.try_recv()) {
            conflicts_result = None;
            is_verified = false;
            prompts::notify(message);
        }

        if let Some(Ok(protection)) = protection_rx.as_ref().map(|result| result.try_recv()) {
            protection_rx = None;
            let text = format!("viadns — {}", protection.describe());
            let _ = tray.set_tooltip(Some(&text));
            status_item.set_text(text);
            // Never on top of another question.
            #[cfg(target_os = "windows")]
            if protection == Protection::Protected
                && update_available.is_none()
                && conflicts_found.is_none()
                && conflicts_answer.is_none()
                && controller.is_star_question_due()
            {
                star_answer = Some(prompts::ask_star());
            }
        }

        #[cfg(target_os = "windows")]
        if let Some(Ok(accepted)) = star_answer.as_ref().map(|answer| answer.try_recv()) {
            star_answer = None;
            if accepted {
                let _ = controller.open_star_page();
            }
        }

        if restart_at.is_some_and(|at| Instant::now() >= at) {
            restart_at = None;
            last_restart = Some(Instant::now());
            let result = controller.start();
            was_running = controller.is_running();
            sync_ui(was_running, &tray, &icons, &status_item, &toggle_item);
            if let Err(err) = result {
                show_error(&err, &tray, &status_item);
            }
        }

        *control_flow = ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(120));
    });
}

#[cfg(target_os = "windows")]
fn report_update_check(title: &str, details: &str, update_item: &MenuItem) {
    update_item.set_text("Check for Updates");
    prompts::notify(format!("{title}\n\n{details}"));
}

/// Linux has no message box here, so the menu item itself shows the result.
#[cfg(not(target_os = "windows"))]
fn report_update_check(title: &str, _details: &str, update_item: &MenuItem) {
    update_item.set_text(title);
}

/// Linux trays have no tooltip, so errors also go into the menu.
fn show_error(err: &str, tray: &TrayIcon, status_item: &MenuItem) {
    let text = format!("viadns — {err}");
    let _ = tray.set_tooltip(Some(&text));
    status_item.set_text(text);
}

fn sync_ui(
    running: bool,
    tray: &TrayIcon,
    icons: &TrayIcons,
    status_item: &MenuItem,
    toggle_item: &MenuItem,
) {
    if running {
        let _ = tray.set_icon(Some(icons.active.clone()));
        let _ = tray.set_tooltip(Some("viadns — On, checking…"));
        status_item.set_text("viadns — On, checking…");
        toggle_item.set_text("Stop");
    } else {
        let _ = tray.set_icon(Some(icons.inactive.clone()));
        let _ = tray.set_tooltip(Some("viadns — Stopped"));
        status_item.set_text("viadns — Stopped");
        toggle_item.set_text("Start");
    }
}
