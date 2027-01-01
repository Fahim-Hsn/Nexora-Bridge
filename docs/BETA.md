# Beta test of Nexora Bridge 1.0

Thank you for testing. You need a Windows 10 or 11 PC and a Mac with macOS 12 or later on the same home network, and about 15 minutes for the setup. After that, just use both computers as usual for a week.

## Before you start

- Use the files you got from Fahim, the same version on both computers. `aarch64` is for a Mac with Apple silicon, `x64.dmg` for an Intel Mac.
- The installers are not signed yet, so both systems warn about them. That is expected.
- The program runs with administrator rights on Windows and needs the Accessibility permission on the Mac, because it has to move the mouse and type for you. It never records what you type.
- Quit Barrier, Synergy, Input Leap or Deskflow. Two such programs fight over the mouse.

## Set up

Follow [Install](../README.md#install) and [Use](../README.md#use) in the README. Please note how long it takes and where you got stuck.

## Try these once

1. Move the mouse from the PC to the Mac and back. Do the same with the mouse or trackpad of the Mac.
2. Type on the other computer, with capital letters and the shortcuts you use most.
3. Click, double-click, drag a window, scroll.
4. Copy a text on one computer and paste it on the other. Then a picture.
5. Press `Ctrl+Alt+Home` on the PC while the cursor is on the Mac. The cursor comes back.
6. Let each computer sleep and wake it up. The bridge connects again by itself.
7. Restart each computer and sign in. The bridge starts by itself.
8. If you have more than one monitor on a computer: cross from each of them. We could not test this ourselves, so your result matters most here.

## If the mouse or keyboard gets stuck

Press `Ctrl+Alt+Home` or `Ctrl+Alt+Esc` (`Ctrl+Option+Esc` on a Mac). If that does not help, turn off the Wi-Fi of one computer or unplug its cable: each computer gets its own mouse and keyboard back after about 3 seconds.

**On the Mac, press Stop in the window before you turn off the Accessibility permission or remove its entry.** Taking it away from a running bridge may freeze the Mac.

## Report a problem

Send Fahim:

- what you did, what happened, and the time on the clock
- the Windows and macOS versions, and how many monitors each computer has
- a support bundle from **both** computers: open the **Health** page and press **Export for support**. It holds logs and settings, never what you typed. The logs contain the names of your computers and their addresses in your home network.

These stop the release, so please tell us at once: a computer freezes, a key or button stays pressed, you cannot get the mouse back, or the bridge does not start.

## At the end of the week

Please answer briefly, also if all went well:

1. Did it work every day? What annoyed you?
2. Did the mouse feel like one connected directly?
3. Would you keep using it?

To remove it: **Settings → Apps** on Windows; on the Mac see [Removing it](../packaging/macos/README.md#removing-it).
