// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! The keyboards and input methods Windows offers in this session, as its switcher shows them: one line each. Only reads.
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx};
use windows::Win32::UI::TextServices::*;
use windows::core::Interface;

fn main() -> windows::core::Result<()> {
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let profiles: ITfInputProcessorProfiles = CoCreateInstance(&CLSID_TF_InputProcessorProfiles, None, CLSCTX_INPROC_SERVER)?;
        let all = profiles.cast::<ITfInputProcessorProfileMgr>()?.EnumProfiles(0)?;
        let (mut offered, mut others) = (0, 0);
        for _ in 0..1000 {
            let (mut one, mut got) = ([TF_INPUTPROCESSORPROFILE::default()], 0);
            if all.Next(&mut one, &mut got).is_err() || got == 0 {
                break;
            }
            let p = &one[0];
            if p.catid != GUID_TFCAT_TIP_KEYBOARD || p.dwFlags & TF_IPP_FLAG_ENABLED == 0 {
                others += 1;
                continue;
            }
            offered += 1;
            let name = if p.dwProfileType == TF_PROFILETYPE_INPUTPROCESSOR {
                String::from_utf16_lossy(&profiles.GetLanguageProfileDescription(&p.clsid, p.langid, &p.guidProfile)?)
            } else {
                format!("keyboard {:08X}", p.hkl.0 as usize as u32)
            };
            println!("{:04x} {name}{}", p.langid, if p.dwFlags & TF_IPP_FLAG_ACTIVE != 0 { ", active" } else { "" });
        }
        println!("{offered} offered, {others} more are known to Windows but switched off");
    }
    Ok(())
}
