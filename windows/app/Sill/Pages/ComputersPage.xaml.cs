using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Text;
using System.Text.Json.Nodes;
using System.Threading.Tasks;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Input;
using Windows.System;

namespace Sill;

/// The computers this PC views and controls (ADR-11): sill-view.exe, installed beside
/// sill-host.exe, keeps them (DPAPI) and opens the viewer window; this page runs it for the list,
/// pairing and forgetting, and starts its window. It shows only what sill-view prints, never a
/// code it was given.
public sealed partial class ComputersPage : SillPage
{
    /// The viewer windows this app started, by computer, so a second Connect brings one forward.
    static readonly Dictionary<string, Process> Viewers = new();

    public ComputersPage()
    {
        InitializeComponent();
        StartFullScreen.IsChecked = File.Exists(FullScreenFile);
        _ = Reload();
    }

    /// "Start in full screen", remembered for every computer: this file's presence.
    static string FullScreenFile => Path.Combine(
        Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "Sill", "viewer", "start-fullscreen");

    void OnStartFullScreen(object sender, RoutedEventArgs e)
    {
        try
        {
            if (StartFullScreen.IsChecked == true)
            {
                Directory.CreateDirectory(Path.GetDirectoryName(FullScreenFile)!);
                File.WriteAllText(FullScreenFile, "1");
            }
            else if (File.Exists(FullScreenFile)) File.Delete(FullScreenFile);
        }
        catch (Exception ex)
        {
            Show(InfoBarSeverity.Warning, "Not saved", ex.Message);
        }
    }

    protected override void Render(Status? s) { }

    /// sill-view.exe: beside the host (the install's root, one up from app\), or beside the app
    /// while developing.
    static string? Viewer()
    {
        var app = AppContext.BaseDirectory;
        foreach (var p in new[] { Path.Combine(app, "..", "sill-view.exe"), Path.Combine(app, "sill-view.exe") })
            if (File.Exists(p)) return Path.GetFullPath(p);
        return null;
    }

    static ProcessStartInfo Start(string exe, bool output, params string[] args)
    {
        var psi = new ProcessStartInfo(exe)
        {
            UseShellExecute = false, CreateNoWindow = true,
            RedirectStandardOutput = output, RedirectStandardError = true, StandardErrorEncoding = Encoding.UTF8,
        };
        if (output) psi.StandardOutputEncoding = Encoding.UTF8;
        foreach (var a in args) psi.ArgumentList.Add(a);
        return psi;
    }

    /// The last non-empty line sill-view wrote to stderr, without its "sill-view: " prefix.
    static string LastLine(string error)
    {
        var last = error.Split('\n').Select(l => l.Trim()).LastOrDefault(l => l.Length > 0) ?? "";
        return last.StartsWith("sill-view: ") ? last["sill-view: ".Length..] : last;
    }

    /// Runs sill-view and returns (exit code, stdout, the last line of stderr).
    static async Task<(int code, string output, string error)> RunViewer(params string[] args)
    {
        if (StatusService.Shared.Demo)
            return args[0] == "list"
                ? (0, Sill.Demo.Computers(), "")
                : (1, "", "Demo mode: nothing is paired or changed.");
        var exe = Viewer();
        if (exe is null) return (-1, "", "sill-view.exe is not installed beside Bridge.");
        using var p = Process.Start(Start(exe, true, args));
        if (p is null) return (-1, "", "sill-view.exe did not start.");
        // Both at once, so a full stderr pipe cannot stall the child while stdout is read.
        var output = p.StandardOutput.ReadToEndAsync();
        var error = p.StandardError.ReadToEndAsync();
        await Task.WhenAll(output, error);
        await p.WaitForExitAsync();
        var last = LastLine(error.Result);
        if (last.Length == 0 && p.ExitCode != 0) last = $"sill-view exited with code {p.ExitCode}.";
        return (p.ExitCode, output.Result, last);
    }

    async Task Reload()
    {
        LoadingRing.Visibility = Visibility.Visible;
        LoadingRing.IsActive = true;
        var (code, output, error) = await RunViewer("list", "--json");
        LoadingRing.IsActive = false;
        LoadingRing.Visibility = Visibility.Collapsed;
        List.Children.Clear();
        if (code != 0)
        {
            Empty.Visibility = Visibility.Collapsed;
            Show(InfoBarSeverity.Error, "Could not read the paired computers", error);
            return;
        }
        var rows = JsonNode.Parse(output) as JsonArray ?? new JsonArray();
        Empty.Visibility = rows.Count == 0 ? Visibility.Visible : Visibility.Collapsed;
        var now = DateTimeOffset.UtcNow.ToUnixTimeMilliseconds() / 1000.0;
        foreach (var r in rows)
        {
            var name = r?["name"]?.GetValue<string>() ?? "Computer";
            var id = r?["macID"]?.GetValue<string>() ?? "";
            var address = r?["address"]?.GetValue<string>();
            var paired = r?["pairedAt"]?.GetValue<double>() ?? now;
            var detail = string.Join(" · ", new[] { address ?? "", $"paired {Format.Ago(paired, now)}" }.Where(x => x.Length > 0));
            var trailing = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8 };
            trailing.Children.Add(Ui.TextButton("Connect", () => Connect(id, name), $"Connect to {name}", accent: true));
            trailing.Children.Add(Ui.TextButton("Forget", () => Forget(id, name), $"Forget {name}"));
            var row = Ui.Row("", name, detail, trailing);
            if (id.Length > 0) ToolTipService.SetToolTip(row, $"ID {id}");
            List.Children.Add(row);
        }
    }

    /// After the list is rebuilt: the first row's Connect button, or the address box.
    void FocusFirst()
    {
        if (List.Children.FirstOrDefault() is Border { Child: Grid g }
            && g.Children.OfType<StackPanel>().LastOrDefault()?.Children.FirstOrDefault() is Control c)
            c.Focus(FocusState.Programmatic);
        else
            Address.Focus(FocusState.Programmatic);
    }

    void Show(InfoBarSeverity severity, string title, string message)
    {
        Result.Severity = severity;
        Result.Title = title;
        Result.Message = message;
        Result.IsOpen = true;
    }

    void OnFieldKey(object sender, KeyRoutedEventArgs e)
    {
        if (e.Key != VirtualKey.Enter || !PairButton.IsEnabled) return;
        e.Handled = true;
        OnPair(PairButton, new RoutedEventArgs());
    }

    async void OnPair(object sender, RoutedEventArgs e)
    {
        var address = Address.Text.Trim();
        var code = Code.Text.Trim();
        string[] args;
        if (code.StartsWith("sill://", StringComparison.OrdinalIgnoreCase))
            args = address.Length > 0 ? new[] { "pairlink", code, address } : new[] { "pairlink", code };
        else
        {
            var digits = new string(code.Where(char.IsDigit).ToArray());
            if (address.Length == 0 || digits.Length != 12)
            {
                Show(InfoBarSeverity.Warning, "Address and code needed", "Type the other computer's address and the 12-digit code its Bridge shows, or paste its pairing link.");
                return;
            }
            args = new[] { "pair", address, digits };
        }
        PairButton.IsEnabled = false;
        Busy.Visibility = Visibility.Visible;
        Busy.IsActive = true;
        Result.IsOpen = false;
        try
        {
            var (exit, output, error) = await RunViewer(args);
            if (exit == 0)
            {
                // Only the last line ("Paired with …"), not the progress printed before it.
                var done = output.Split('\n').Select(l => l.Trim()).LastOrDefault(l => l.Length > 0) ?? "";
                Show(InfoBarSeverity.Success, "Paired", done);
                Code.Text = "";
                await Reload();
            }
            else
                Show(InfoBarSeverity.Error, "Pairing failed", error.Replace("pairing failed: ", ""));
        }
        finally
        {
            Busy.IsActive = false;
            Busy.Visibility = Visibility.Collapsed;
            PairButton.IsEnabled = true;
        }
    }

    /// Opens the viewer window, or brings forward the one already open for this computer. If the
    /// viewer ends with an error, its last stderr line is shown here.
    async void Connect(string id, string name)
    {
        if (StatusService.Shared.Demo) { Show(InfoBarSeverity.Informational, $"Connecting to {name}", "The viewer opens in its own window."); return; }
        if (Viewers.TryGetValue(id, out var running) && !running.HasExited)
        {
            running.Refresh();
            if (running.MainWindowHandle != IntPtr.Zero) Native.Foreground(running.MainWindowHandle);
            return;
        }
        var exe = Viewer();
        if (exe is null) { Show(InfoBarSeverity.Error, "Viewer missing", "sill-view.exe is not installed beside Bridge."); return; }
        Process? p;
        try
        {
            p = Process.Start(StartFullScreen.IsChecked == true
                ? Start(exe, false, "connect", id, "--fullscreen")
                : Start(exe, false, "connect", id));
        }
        catch (Exception ex)
        {
            Show(InfoBarSeverity.Error, "The viewer did not start", ex.Message);
            return;
        }
        if (p is null) { Show(InfoBarSeverity.Error, "The viewer did not start", "sill-view.exe did not start."); return; }
        Viewers[id] = p;
        var connecting = $"Connecting to {name}";
        Show(InfoBarSeverity.Informational, connecting, "The viewer opens in its own window.");
        try
        {
            // Line by line, keeping only the last: a long session may log a lot.
            var last = "";
            while (await p.StandardError.ReadLineAsync() is string line)
                if (line.Trim().Length > 0) last = LastLine(line);
            await p.WaitForExitAsync();
            if (p.ExitCode != 0)
            {
                Show(InfoBarSeverity.Error, $"Could not connect to {name}", last.Length > 0 ? last : $"The viewer exited with code {p.ExitCode}.");
            }
            else if (Result.IsOpen && Result.Title == connecting)
                Result.IsOpen = false;
        }
        catch (Exception ex)
        {
            App.Log("viewer: " + ex.Message);
        }
        finally
        {
            if (Viewers.TryGetValue(id, out var v) && ReferenceEquals(v, p)) Viewers.Remove(id);
            p.Dispose();
        }
    }

    async void Forget(string id, string name)
    {
        var dialog = new ContentDialog
        {
            XamlRoot = XamlRoot,
            Title = $"Forget {name}?",
            Content = "This PC will need its pairing code again to connect to it.",
            PrimaryButtonText = "Forget",
            CloseButtonText = "Cancel",
            DefaultButton = ContentDialogButton.Close,
        };
        if (await dialog.ShowAsync() != ContentDialogResult.Primary) return;
        var (exit, _, error) = await RunViewer("forget", id);
        if (exit != 0) Show(InfoBarSeverity.Error, "Could not forget it", error);
        await Reload();
        FocusFirst();
    }
}
