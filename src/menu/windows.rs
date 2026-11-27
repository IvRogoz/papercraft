use std::{cell::Cell, io, mem::ManuallyDrop, ptr::null_mut};

use easy_imgui_window::{
    AppEvent, EventLoopExt,
    winit::{
        event_loop::EventLoopProxy,
        raw_window_handle::{HasWindowHandle, RawWindowHandle},
        window::Window,
    },
};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, WPARAM},
    UI::{
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::{
            AppendMenuW, CheckMenuItem, CreateMenu, CreatePopupMenu, DestroyMenu, DrawMenuBar,
            EnableMenuItem, GetMenu, HMENU, MF_BYCOMMAND, MF_CHECKED, MF_ENABLED, MF_GRAYED,
            MF_POPUP, MF_SEPARATOR, MF_STRING, MF_UNCHECKED, SetMenu, WM_COMMAND, WM_NCDESTROY,
        },
    },
};

use super::{BAR, Command, Entry, ItemState, caption};
use crate::{GlobalContext, MainLoopEvent};

type Proxy = EventLoopProxy<AppEvent<Box<GlobalContext>>>;

struct Listener {
    proxy: Proxy,
    alive: Cell<bool>,
}

pub struct NativeMenu {
    window: HWND,
    handle: HMENU,
    items: Vec<NativeItem>,
    listener: Box<Listener>,
}

struct NativeItem {
    command: Command,
    parent: HMENU,
    state: Cell<ItemState>,
}

// A menu which has not yet been handed to a window or parent menu.
struct DetachedMenu(HMENU);

impl DetachedMenu {
    fn transfer(self) -> HMENU {
        ManuallyDrop::new(self).0
    }
}

impl Drop for DetachedMenu {
    fn drop(&mut self) {
        unsafe { DestroyMenu(self.0) };
    }
}

impl NativeMenu {
    pub fn attach(window: &Window, proxy: Proxy) -> anyhow::Result<Self> {
        let RawWindowHandle::Win32(win32) = window.window_handle()?.as_raw() else {
            anyhow::bail!("expected a Win32 window handle");
        };
        let window = win32.hwnd.get() as HWND;
        let (menu, items) = create_menu()?;
        let listener = Box::new(Listener {
            proxy,
            alive: Cell::new(true),
        });
        // SAFETY: The boxed listener outlives the subclass registration on this UI thread.
        unsafe {
            if SetWindowSubclass(
                window,
                Some(window_proc),
                1,
                (&raw const *listener) as usize,
            ) == 0
            {
                return Err(io::Error::last_os_error().into());
            }
            if SetMenu(window, menu.0) == 0 {
                let error = io::Error::last_os_error();
                RemoveWindowSubclass(window, Some(window_proc), 1);
                return Err(error.into());
            }
        }
        Ok(Self {
            window,
            handle: menu.transfer(),
            items,
            listener,
        })
    }

    pub fn update_language(&mut self) -> io::Result<()> {
        let (menu, items) = create_menu()?;
        unsafe {
            if SetMenu(self.window, menu.0) == 0 {
                return Err(io::Error::last_os_error());
            }
            DestroyMenu(self.handle);
        }
        self.handle = menu.transfer();
        self.items = items;
        Ok(())
    }

    pub fn sync(&self, app: &GlobalContext, blocked: bool) {
        for item in &self.items {
            let mut state = item.command.state(app);
            state.enabled &= !blocked;
            let previous = item.state.replace(state);

            // The entries belong to this window's attached menu and IDs are stable.
            unsafe {
                let id = item.command as u32;
                if state.enabled != previous.enabled {
                    let flag = if state.enabled { MF_ENABLED } else { MF_GRAYED };
                    EnableMenuItem(item.parent, id, MF_BYCOMMAND | flag);
                }
                if state.checked != previous.checked {
                    let flag = if state.checked {
                        MF_CHECKED
                    } else {
                        MF_UNCHECKED
                    };
                    CheckMenuItem(item.parent, id, MF_BYCOMMAND | flag);
                }
            }
        }
    }

    pub fn command(&self, id: u16) -> Option<Command> {
        self.items
            .iter()
            .find(|item| item.command as u16 == id)
            .map(|item| item.command)
    }
}

impl Drop for NativeMenu {
    fn drop(&mut self) {
        // An attached menu is owned by the window at WM_NCDESTROY.
        if self.listener.alive.get() {
            unsafe {
                RemoveWindowSubclass(self.window, Some(window_proc), 1);
                if GetMenu(self.window) != self.handle || SetMenu(self.window, null_mut()) != 0 {
                    DestroyMenu(self.handle);
                    DrawMenuBar(self.window);
                }
            }
        }
    }
}

unsafe extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    subclass: usize,
    data: usize,
) -> LRESULT {
    // SAFETY: attach registers the stable Listener pointer on this same thread.
    let listener = unsafe { &*(data as *const Listener) };
    if let Some(id) = menu_command_id(message, wparam, lparam) {
        let _ = listener.proxy.send_user(MainLoopEvent::Menu(id));
        return 0;
    }
    if message == WM_NCDESTROY {
        listener.alive.set(false);
        unsafe { RemoveWindowSubclass(window, Some(window_proc), subclass) };
    }
    unsafe { DefSubclassProc(window, message, wparam, lparam) }
}

fn menu_command_id(message: u32, wparam: WPARAM, lparam: LPARAM) -> Option<u16> {
    let id = wparam as u16;
    (message == WM_COMMAND
        && lparam == 0
        && wparam >> 16 == 0
        && (Command::Open as u16..=Command::License as u16).contains(&id))
    .then_some(id)
}

fn create_menu() -> io::Result<(DetachedMenu, Vec<NativeItem>)> {
    let mut items = Vec::new();
    let menu = add_entries(BAR, false, &mut items)?;
    Ok((menu, items))
}

fn add_entries(
    entries: &[Entry],
    popup: bool,
    items: &mut Vec<NativeItem>,
) -> io::Result<DetachedMenu> {
    let handle = unsafe {
        if popup {
            CreatePopupMenu()
        } else {
            CreateMenu()
        }
    };
    if handle.is_null() {
        return Err(io::Error::last_os_error());
    }
    let menu = DetachedMenu(handle);
    for entry in entries {
        match *entry {
            Entry::Item(command, label, shortcut) => {
                let mut label = caption(label).replace('&', "&&");
                if !shortcut.is_empty() {
                    label.push('\t');
                    label.push_str(shortcut);
                }
                append(handle, MF_STRING, command as usize, &label)?;
                items.push(NativeItem {
                    command,
                    parent: handle,
                    state: Cell::new(ItemState {
                        enabled: true,
                        checked: false,
                    }),
                });
            }
            Entry::Submenu(label, children) => {
                let submenu = add_entries(children, true, items)?;
                let label = caption(label).replace('&', "&&");
                let label = if popup { label } else { format!("&{label}") };
                append(handle, MF_POPUP | MF_STRING, submenu.0 as usize, &label)?;
                submenu.transfer();
            }
            Entry::Separator => append(handle, MF_SEPARATOR, 0, "")?,
        }
    }
    Ok(menu)
}

fn append(menu: HMENU, flags: u32, id: usize, label: &str) -> io::Result<()> {
    let text: Vec<u16> = label.encode_utf16().chain([0]).collect();
    if unsafe { AppendMenuW(menu, flags, id, text.as_ptr()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetMenuItemCount, GetMenuItemID, GetMenuStringW, GetSubMenu, MF_BYPOSITION,
    };

    #[test]
    fn native_menu_contains_live_command_ids_without_a_window() {
        let (menu, items) = create_menu().unwrap();
        assert_eq!(unsafe { GetMenuItemCount(menu.0) }, 6);
        for (position, name) in ["&File", "&Edit", "&Model", "&Sheets", "&View", "&Help"]
            .into_iter()
            .enumerate()
        {
            let mut label = [0; 32];
            let len = unsafe {
                GetMenuStringW(
                    menu.0,
                    position as u32,
                    label.as_mut_ptr(),
                    label.len() as i32,
                    MF_BYPOSITION,
                )
            };
            assert_eq!(String::from_utf16_lossy(&label[..len as usize]), name);
        }
        let file = unsafe { GetSubMenu(menu.0, 0) };
        assert_eq!(unsafe { GetMenuItemID(file, 0) }, Command::Open as u32);
        assert_eq!(unsafe { GetMenuItemID(file, 4) }, Command::Import as u32);
        assert_eq!(
            items.len(),
            (Command::License as u16 - Command::Open as u16 + 1) as usize
        );
        for item in &items {
            let id = item.command as u16;
            assert_eq!(menu_command_id(WM_COMMAND, id as usize, 0), Some(id));
            assert_eq!(menu_command_id(WM_COMMAND, id as usize, 1), None);
            assert_eq!(
                menu_command_id(WM_COMMAND, (1 << 16) | id as usize, 0),
                None
            );
        }
    }
}
