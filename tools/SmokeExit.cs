using System;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Text;

public static class SmokeExit {
    sealed class DialogRefusedException : InvalidOperationException {
        public DialogRefusedException(string message) : base(message) { }
    }
    const string Title = "AI Relay 风险确认";
    const string Body = "设置或日志设置有未保存的更改。退出将丢弃这些更改，确定退出吗？";
    const int IDYES = 6, IDNO = 7;
    delegate bool EnumProc(IntPtr h, IntPtr unused);
    [DllImport("kernel32.dll")] static extern uint GetProcessId(IntPtr process);
    [DllImport("kernel32.dll")] static extern uint WaitForSingleObject(IntPtr process, uint timeout);
    [DllImport("kernel32.dll", CharSet=CharSet.Unicode)] static extern bool QueryFullProcessImageNameW(IntPtr process, uint flags, StringBuilder path, ref int length);
    [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc callback, IntPtr unused);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern int GetClassNameW(IntPtr h, StringBuilder text, int size);
    [DllImport("user32.dll")] static extern IntPtr GetWindow(IntPtr h, uint relation);
    [DllImport("user32.dll")] static extern IntPtr GetParent(IntPtr h);
    [DllImport("user32.dll")] static extern int GetWindowLongW(IntPtr h, int index);
    [DllImport("user32.dll")] static extern int GetDlgCtrlID(IntPtr h);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] static extern bool IsWindowEnabled(IntPtr h);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern IntPtr SendMessageTimeoutW(IntPtr h, uint msg, UIntPtr w, StringBuilder text, uint flags, uint timeout, out UIntPtr result);
    [DllImport("user32.dll")] static extern bool PostMessageW(IntPtr h, uint msg, UIntPtr w, IntPtr l);

    public static void CheckProcess(IntPtr handle, uint pid, string exe) {
        var path = new StringBuilder(32768);
        int length = path.Capacity;
        if (pid == 0 || GetProcessId(handle) != pid || WaitForSingleObject(handle, 0) != 258 ||
            !QueryFullProcessImageNameW(handle, 0, path, ref length) || !String.Equals(path.ToString(), exe, StringComparison.OrdinalIgnoreCase))
            throw new InvalidOperationException("Pinned process or executable identity lost");
    }

    static bool Owned(IntPtr h, uint pid, string cls) {
        uint actual;
        if (h == IntPtr.Zero || GetWindowThreadProcessId(h, out actual) == 0 || actual != pid) return false;
        var name = new StringBuilder(64);
        return GetClassNameW(h, name, name.Capacity) > 0 && name.ToString() == cls;
    }

    static IntPtr Dialog(uint pid) {
        IntPtr found = IntPtr.Zero;
        if (!EnumWindows(delegate(IntPtr h, IntPtr unused) {
            if (Owned(h, pid, "#32770") && IsWindowVisible(h)) {
                if (found != IntPtr.Zero) return false;
                found = h;
            }
            return true;
        }, IntPtr.Zero)) throw new DialogRefusedException("Ambiguous or unavailable exit dialog; no input sent");
        return found;
    }

    // WM_GETTEXT is marshalled by user32. Leave room for a suffix so a truncated prefix never matches.
    static bool Matches(IntPtr h, string expected, Func<int> remaining) {
        int ms = Math.Min(500, remaining());
        var text = new StringBuilder(expected.Length + 2);
        UIntPtr count;
        return ms > 0 && SendMessageTimeoutW(h, 13, new UIntPtr((uint)text.Capacity), text, 0x22, (uint)ms, out count) != IntPtr.Zero
            && count.ToUInt64() == (ulong)expected.Length && text.ToString() == expected;
    }

    static IntPtr ExitButton(IntPtr dialog, IntPtr main, uint pid, Func<int> remaining, bool discard) {
        if (!Owned(main, pid, "AIRelay.Window.v1") || !Owned(dialog, pid, "#32770") || GetWindow(dialog, 4) != main
            || !IsWindowEnabled(dialog) || !Matches(dialog, Title, remaining)) return IntPtr.Zero;
        IntPtr yes = IntPtr.Zero, no = IntPtr.Zero;
        bool body = false;
        int count = 0;
        for (IntPtr h = GetWindow(dialog, 5); h != IntPtr.Zero; h = GetWindow(h, 2)) {
            if (++count > 16 || GetParent(h) != dialog) return IntPtr.Zero;
            if (!IsWindowVisible(h)) continue;
            int style = GetWindowLongW(h, -16);
            if (Owned(h, pid, "Static")) {
                if ((style & 31) == 3) continue; // SS_ICON, not the message text.
                if (body || !Matches(h, Body, remaining)) return IntPtr.Zero;
                body = true;
            } else if (Owned(h, pid, "Button") && IsWindowEnabled(h)) {
                int id = GetDlgCtrlID(h);
                if (id == IDYES && yes == IntPtr.Zero && (style & 15) == 0) yes = h;
                else if (id == IDNO && no == IntPtr.Zero && (style & 15) == 1) no = h; // BS_DEFPUSHBUTTON
                else return IntPtr.Zero;
            } else return IntPtr.Zero;
        }
        if (!body || no == IntPtr.Zero || yes == IntPtr.Zero) return IntPtr.Zero;
        return discard ? yes : no;
    }

    public static bool WaitForExit(Process child, IntPtr main, int timeoutMs, Action verifyIdentity) {
        return Wait(child, main, timeoutMs, verifyIdentity, true, false);
    }

    // Only for cleanup callers with an existing, separately identity-checked timeout fallback.
    public static bool WaitForCleanup(Process child, IntPtr main, int timeoutMs, Action verifyIdentity) {
        var clock = Stopwatch.StartNew();
        try { return WaitForExit(child, main, timeoutMs, verifyIdentity); }
        catch (DialogRefusedException) {
            // Never retry input or turn a failed process identity check into a timeout.
            return child.WaitForExit((int)Math.Max(0, timeoutMs - clock.ElapsedMilliseconds));
        }
    }

    public static bool Answer(Process child, IntPtr main, int timeoutMs, Action verifyIdentity, bool discard) {
        return Wait(child, main, timeoutMs, verifyIdentity, discard, true);
    }

    static bool Wait(Process child, IntPtr main, int timeoutMs, Action verifyIdentity, bool discard, bool requireAnswer) {
        var clock = Stopwatch.StartNew();
        Func<int> remaining = () => (int)Math.Max(0, timeoutMs - clock.ElapsedMilliseconds);
        uint pid = (uint)child.Id;
        while (!child.WaitForExit(Math.Min(40, remaining()))) {
            if (remaining() == 0) return false;
            IntPtr dialog = Dialog(pid);
            if (dialog == IntPtr.Zero) continue;
            verifyIdentity(); // Run the caller's original live-child checks only while input is needed.
            IntPtr button = ExitButton(dialog, main, pid, remaining, discard);
            if (child.HasExited || GetProcessId(child.Handle) != pid || !Owned(main, pid, "AIRelay.Window.v1"))
                throw new InvalidOperationException("Test child or main window identity lost");
            if (button == IntPtr.Zero || Dialog(pid) != dialog || GetWindow(dialog, 4) != main || !IsWindowEnabled(dialog)
                || !Owned(button, pid, "Button") || GetParent(button) != dialog || !IsWindowVisible(button) || !IsWindowEnabled(button)
                || GetDlgCtrlID(button) != (discard ? IDYES : IDNO) || remaining() == 0)
                throw new DialogRefusedException("Unexpected or stale dialog; refusing exit confirmation");
            if (!PostMessageW(button, 0xF5, UIntPtr.Zero, IntPtr.Zero)) throw new DialogRefusedException("Exit BM_CLICK failed");
            return !discard || child.WaitForExit(remaining()); // At most one click, no second timeout budget.
        }
        return !requireAnswer;
    }
}
