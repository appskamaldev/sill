using System;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Text;
using System.Text.Json.Nodes;
using System.Threading.Tasks;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;

namespace Sill;

/// The computers this PC views and controls (ADR-11): sill-view.exe, installed beside
/// sill-host.exe, keeps them (DPAPI) and opens the viewer window; this page runs it for the list,
/// pairing and forgetting, and starts its window. It shows only what sill-view prints, never a
/// code it was given.
public sealed partial class ComputersPage : SillPage
{
    public ComputersPage()
    {
        InitializeComponent();
        _ = Reload();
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

    static ProcessStartInfo Start(string exe, params string[] args)
    {
        var psi = new ProcessStartInfo(exe) { UseShellExecute = false, CreateNoWindow = true, RedirectStandardOutput = true, RedirectStandardError = true, StandardOutputEncoding = Encoding.UTF8, StandardErrorEncoding = Encoding.UTF8 };
        foreach (var a in args) psi.ArgumentList.Add(a);
        return psi;
    }

    /// Runs sill-view and returns (exit code, stdout, the last line of stderr).
    static async Task<(int code, string output, string error)> RunViewer(params string[] args)
    {
        if (StatusService.Shared.Demo)
            return args[0] == "list"
                ? (0, Sill.Demo.Computers(), "")
                : (1, "", "Demo mode: nothing is paired or changed.");
        var exe = Viewer();
        if (exe is null) return (-1, "", "sill-view.exe is not installed beside Sill.");
        using var p = Process.Start(Start(exe, args));
        if (p is null) return (-1, "", "sill-view.exe did not start.");
        var output = await p.StandardOutput.ReadToEndAsync();
        var error = await p.StandardError.ReadToEndAsync();
        await p.WaitForExitAsync();
        var last = error.Split('\n').Select(l => l.Trim()).LastOrDefault(l => l.Length > 0) ?? "";
        return (p.ExitCode, output, last.StartsWith("sill-view: ") ? last["sill-view: ".Length..] : last);
    }

    async Task Reload()
    {
        var (code, output, error) = await RunViewer("list", "--json");
        List.Children.Clear();
        if (code != 0)
        {
            Empty.Visibility = Visibility.Visible;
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
            var detail = string.Join(" · ", new[] { address ?? "", $"paired {Format.Ago(paired, now)}", id }.Where(x => x.Length > 0));
            var trailing = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8 };
            trailing.Children.Add(Ui.TextButton("Connect", () => Connect(id, name), $"Connect to {name}", accent: true));
            trailing.Children.Add(Ui.TextButton("Forget", () => Forget(id, name), $"Forget {name}"));
            List.Children.Add(Ui.Row("", name, detail, trailing));
        }
    }

    void Show(InfoBarSeverity severity, string title, string message)
    {
        Result.Severity = severity;
        Result.Title = title;
        Result.Message = message;
        Result.IsOpen = true;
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
                Show(InfoBarSeverity.Warning, "Address and code needed", "Type the other computer's address and the 12-digit code its Sill shows, or paste its pairing link.");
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
                Show(InfoBarSeverity.Success, "Paired", output.Trim());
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

    void Connect(string id, string name)
    {
        if (StatusService.Shared.Demo) { Show(InfoBarSeverity.Informational, $"Connecting to {name}", "The viewer opens in its own window."); return; }
        var exe = Viewer();
        if (exe is null) { Show(InfoBarSeverity.Error, "Viewer missing", "sill-view.exe is not installed beside Sill."); return; }
        var psi = new ProcessStartInfo(exe) { UseShellExecute = false, CreateNoWindow = true };
        psi.ArgumentList.Add("connect");
        psi.ArgumentList.Add(id);
        try
        {
            Process.Start(psi);
            Show(InfoBarSeverity.Informational, $"Connecting to {name}", "The viewer opens in its own window.");
        }
        catch (Exception ex)
        {
            Show(InfoBarSeverity.Error, "The viewer did not start", ex.Message);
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
    }
}
