using System;
using System.ComponentModel;
using System.Runtime.InteropServices;
using System.Security.Principal;

namespace Compat16.PfeProbe {
    // One transient Windows sandbox profile per run. Never switch to the test desktop.
    public sealed class PrivateDesktop : IDisposable {
        [StructLayout(LayoutKind.Sequential)] struct Security {
            public int Length; public IntPtr Descriptor; public int Inherit;
        }
        [DllImport("userenv.dll", CharSet=CharSet.Unicode, ExactSpelling=true)]
        static extern int CreateAppContainerProfile(string name, string display, string description,
            IntPtr capabilities, uint count, out IntPtr sid);
        [DllImport("userenv.dll", CharSet=CharSet.Unicode, ExactSpelling=true)]
        static extern int DeleteAppContainerProfile(string name);
        [DllImport("advapi32.dll")] static extern IntPtr FreeSid(IntPtr sid);
        [DllImport("advapi32.dll", CharSet=CharSet.Unicode, SetLastError=true)]
        static extern bool ConvertStringSecurityDescriptorToSecurityDescriptorW(
            string sddl, uint revision, out IntPtr descriptor, IntPtr size);
        [DllImport("kernel32.dll")] static extern IntPtr LocalFree(IntPtr memory);
        [DllImport("user32.dll", CharSet=CharSet.Unicode, SetLastError=true)]
        static extern IntPtr CreateDesktopW(string name, IntPtr device, IntPtr mode,
            uint flags, uint access, ref Security security);
        [DllImport("user32.dll", SetLastError=true)] static extern bool CloseDesktop(IntPtr desktop);

        public readonly string Name = "Compat16" + Guid.NewGuid().ToString("N");
        public readonly SecurityIdentifier Identity;
        public IntPtr Sid { get; private set; }
        public IntPtr Handle { get; private set; }

        public PrivateDesktop() {
            IntPtr sid;
            Marshal.ThrowExceptionForHR(CreateAppContainerProfile(Name, "Compat16 test",
                "Temporary native guest probe", IntPtr.Zero, 0, out sid));
            Sid = sid;
            var security = new Security { Length = Marshal.SizeOf<Security>() };
            try {
                Identity = new SecurityIdentifier(sid);
                string user;
                using (var current = WindowsIdentity.GetCurrent()) user = current.User.Value;
                // The Win16 worker installs WH_GETMESSAGE and WH_CBT on its own UI
                // thread. Grant HOOKCONTROL on this desktop only, never SWITCHDESKTOP.
                string acl = "D:P(A;;GA;;;SY)(A;;GA;;;" + user + ")(A;;0xcf;;;" + Identity.Value + ")";
                if (!ConvertStringSecurityDescriptorToSecurityDescriptorW(acl, 1, out security.Descriptor, IntPtr.Zero))
                    throw new Win32Exception(Marshal.GetLastWin32Error(), "Desktop ACL");
                Handle = CreateDesktopW(Name, IntPtr.Zero, IntPtr.Zero, 0, 0xc7, ref security);
                if (Handle == IntPtr.Zero) throw new Win32Exception(Marshal.GetLastWin32Error(), "CreateDesktop");
            } catch { Dispose(); throw; }
            finally { if (security.Descriptor != IntPtr.Zero) LocalFree(security.Descriptor); }
        }
        public void Dispose() {
            try {
                if (Handle != IntPtr.Zero) {
                    bool closed = CloseDesktop(Handle);
                    Handle = IntPtr.Zero;
                    if (!closed) throw new Win32Exception(Marshal.GetLastWin32Error(), "CloseDesktop");
                }
            } finally {
                if (Sid != IntPtr.Zero) {
                    FreeSid(Sid); Sid = IntPtr.Zero;
                    Marshal.ThrowExceptionForHR(DeleteAppContainerProfile(Name));
                }
            }
        }
    }
}
