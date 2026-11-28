// The few Win32 calls WinUI does not cover.

using System;
using System.Runtime.InteropServices;
using Microsoft.UI;
using Microsoft.UI.Windowing;
using Microsoft.UI.Xaml;
using Windows.Graphics;

namespace Sill;

static class Native
{
    [DllImport("user32.dll")] static extern uint GetDpiForWindow(IntPtr hwnd);
    [DllImport("dwmapi.dll")] static extern int DwmSetWindowAttribute(IntPtr hwnd, int attr, ref int value, int size);

    [DllImport("user32.dll")] static extern bool SetForegroundWindow(IntPtr hwnd);

    public static void Foreground(Window w) => SetForegroundWindow(Hwnd(w));

    public static void Foreground(IntPtr hwnd) => SetForegroundWindow(hwnd);

    [StructLayout(LayoutKind.Sequential)] struct POINT { public int X, Y; }
    [DllImport("user32.dll")] static extern bool GetCursorPos(out POINT p);

    [DllImport("user32.dll")] static extern IntPtr MonitorFromPoint(POINT p, uint flags);
    [DllImport("shcore.dll")] static extern int GetDpiForMonitor(IntPtr monitor, int type, out uint dpiX, out uint dpiY);

    /// The scale of the display that holds a screen point.
    public static double ScaleAt(PointInt32 at)
    {
        var m = MonitorFromPoint(new POINT { X = at.X, Y = at.Y }, 2 /* MONITOR_DEFAULTTONEAREST */);
        return m != IntPtr.Zero && GetDpiForMonitor(m, 0 /* MDT_EFFECTIVE_DPI */, out var dpi, out _) == 0 && dpi > 0 ? dpi / 96.0 : 1.0;
    }

    /// The pointer, in screen pixels.
    public static PointInt32 Cursor() => GetCursorPos(out var p) ? new PointInt32(p.X, p.Y) : new PointInt32(0, 0);

    public static IntPtr Hwnd(Window w) => WinRT.Interop.WindowNative.GetWindowHandle(w);

    public static AppWindow AppWindowOf(Window w) => AppWindow.GetFromWindowId(Win32Interop.GetWindowIdFromWindow(Hwnd(w)));

    public static double Scale(Window w)
    {
        var dpi = GetDpiForWindow(Hwnd(w));
        return dpi == 0 ? 1.0 : dpi / 96.0;
    }

    /// Sizes the window in DIPs.
    public static void Resize(Window w, double width, double height)
    {
        var s = Scale(w);
        AppWindowOf(w).Resize(new SizeInt32((int)Math.Round(width * s), (int)Math.Round(height * s)));
    }

    /// Applies the app's theme to a window's content and its caption buttons. In high contrast the
    /// caption buttons keep the system's colours.
    public static void Theme(Window w, ElementTheme theme)
    {
        var root = w.Content as FrameworkElement;
        if (root is not null) root.RequestedTheme = theme;
        var tb = AppWindowOf(w).TitleBar;
        if (new Windows.UI.ViewManagement.AccessibilitySettings().HighContrast)
        {
            tb.ButtonBackgroundColor = tb.ButtonInactiveBackgroundColor = null;
            tb.ButtonForegroundColor = tb.ButtonHoverForegroundColor = tb.ButtonInactiveForegroundColor = null;
            tb.ButtonHoverBackgroundColor = tb.ButtonPressedBackgroundColor = null;
            return;
        }
        var dark = theme == ElementTheme.Light ? false
            : theme == ElementTheme.Dark || (root is not null ? root.ActualTheme == ElementTheme.Dark : Application.Current.RequestedTheme == ApplicationTheme.Dark);
        tb.ButtonBackgroundColor = Colors.Transparent;
        tb.ButtonInactiveBackgroundColor = Colors.Transparent;
        tb.ButtonForegroundColor = dark ? Colors.White : Colors.Black;
        tb.ButtonHoverForegroundColor = dark ? Colors.White : Colors.Black;
        tb.ButtonHoverBackgroundColor = dark ? Windows.UI.Color.FromArgb(0x15, 0xFF, 0xFF, 0xFF) : Windows.UI.Color.FromArgb(0x0A, 0, 0, 0);
        tb.ButtonPressedBackgroundColor = dark ? Windows.UI.Color.FromArgb(0x0B, 0xFF, 0xFF, 0xFF) : Windows.UI.Color.FromArgb(0x06, 0, 0, 0);
        tb.ButtonInactiveForegroundColor = dark ? Windows.UI.Color.FromArgb(0x5D, 0xFF, 0xFF, 0xFF) : Windows.UI.Color.FromArgb(0x5C, 0, 0, 0);
    }

    /// Windows 11's rounded corners on a window without a frame.
    public static void Round(Window w)
    {
        int round = 2; // DWMWCP_ROUND
        DwmSetWindowAttribute(Hwnd(w), 33 /* DWMWA_WINDOW_CORNER_PREFERENCE */, ref round, sizeof(int));
    }
}
