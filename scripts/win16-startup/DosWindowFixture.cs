// Local synthetic .COM only. This probe never targets a downloaded program,
// the active desktop, the foreground window or the global keyboard queue.
using System;
using System.ComponentModel;
using System.Runtime.InteropServices;
using System.Text.RegularExpressions;

namespace Compat16.PfeProbe {
    public sealed class DosWindowFixture {
        public const string Name = "UITEST.COM";
        public static byte[] Program(bool polling) {
            byte[] code = {
                0xb8,3,0, 0xcd,0x10, 0xbb,7,0, 0xb8,65,0x0e, 0xcd,0x10, // BIOS mode 3, 'A'
                0x31,0xc0, 0xcd,0x16,                                   // wait for a key
                0xb8,0x13,0, 0xcd,0x10,                                 // VGA mode 13h
                0xb8,0,0xa0, 0x8e,0xc0, 0x26,0xc6,6,0,0,15,             // white pixel at A000:0
                0x31,0xc0, 0xcd,0x16,
                0xb8,3,0, 0xcd,0x10, 0xbb,7,0, 0xb8,66,0x0e, 0xcd,0x10, // back to text, 'B'
                0xb4,0, 0xcd,0x16, 0xeb,0xfa                            // block or poll
            };
            if (polling) code[code.Length - 5] = 1;
            return code;
        }

        [DllImport("user32.dll", SetLastError=true)]
        static extern bool SetWindowPos(IntPtr hwnd, IntPtr after, int x, int y, int cx, int cy, uint flags);
        [DllImport("user32.dll", SetLastError=true)]
        static extern bool PostMessageW(IntPtr hwnd, uint msg, UIntPtr wparam, IntPtr lparam);

        readonly NativeWindowPlatform platform;
        WindowSnapshot original;
        public int Stage { get; private set; }
        public DosWindowFixture(PrivateDesktop desktop) {
            platform = new NativeWindowPlatform(desktop.Handle);
        }

        public void Step(IntPtr job, string log) {
            if (Stage == 4) return;
            var events = Regex.Matches(log, @"(?m)^DISPLAY painted (.+?)\r?\n");
            int needed = Math.Max(1, Stage);
            if (events.Count < needed) return;
            if (events.Count != needed || events[needed-1].Groups[1].Value !=
                    (Stage == 2 ? "vga 320x200" : "text 80x25"))
                throw new InvalidOperationException("Unexpected guest display mode sequence.");
            WindowSnapshot[] windows = platform.Snapshot(job);
            if (windows.Length != 1) throw new InvalidOperationException("Expected one test window.");
            WindowSnapshot frame = windows[0];
            if (!frame.IsFrame || frame.Caption != "Compat16 · " + Name || !Regex.IsMatch(frame.ClassName, @"^VdmDisplayWindow_\d+$")
                    || (frame.Style & 0x40000) == 0 || (Stage > 0 && !original.SameIdentity(frame))
                    || !platform.IsCurrentOwner(job, frame) || !platform.SendNull(frame.Window, 750)
                    || !platform.IsCurrentOwner(job, frame))
                throw new InvalidOperationException("Synthetic display changed identity or stopped responding.");
            if (Stage == 0) {
                original = frame;
                // ASYNCWINDOWPOS | NOACTIVATE | NOZORDER | NOMOVE
                if (!SetWindowPos(frame.Window, IntPtr.Zero, 0, 0, 711, 433, 0x4016))
                    throw new Win32Exception(Marshal.GetLastWin32Error(), "Resize test window");
            } else {
                if (frame.Width != 711 || frame.Height != 433)
                    throw new InvalidOperationException("Window size changed across DOS video modes.");
                // A space advances the fixture at each BIOS wait. Only the
                // synthetic display receives WM_CLOSE, after the last paint.
                bool posted = Stage == 3
                    ? PostMessageW(frame.Window, 0x10, UIntPtr.Zero, IntPtr.Zero)
                    : PostMessageW(frame.Window, 0x102, new UIntPtr(32), new IntPtr(0x390001));
                if (!posted) throw new Win32Exception(Marshal.GetLastWin32Error(), "Post test message");
            }
            ++Stage;
        }
    }
}
