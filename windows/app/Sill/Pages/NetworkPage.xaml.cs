using System;
using System.Text.Json.Nodes;
using System.Linq;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;

namespace Sill;

public sealed partial class NetworkPage : SillPage
{
    bool updating;
    bool confirming;
    string key = "";

    public NetworkPage()
    {
        InitializeComponent();
    }

    protected override void Render(Status? s)
    {
        if (s is null) return;
        updating = true;
        if (!confirming) RequirePairing.IsOn = s.Settings.RequirePairing;
        StartAtLogin.IsOn = s.Settings.StartAtLogin == true;
        AllowFiles.IsOn = s.Settings.AllowFiles != false;
        AllowFiles.IsEnabled = s.Settings.AllowFiles is not null;
        StartAtLogin.IsEnabled = s.Settings.StartAtLogin is not null;
        updating = false;

        var k = string.Join("|", s.Addresses.Select(a => a.Ip)) + s.RemotePort;
        if (k == key) return;
        key = k;
        AddressList.Children.Clear();
        foreach (var a in s.Addresses)
        {
            var v6 = a.Ip.Contains(':');
            var title = a.Kind == "tailscale" ? (v6 ? "Tailscale (IPv6)" : "Tailscale") : (v6 ? "Home network (IPv6)" : "Home network");
            var detail = a.Kind == "tailscale" ? "From anywhere on your tailnet" : "On this Wi‑Fi or Ethernet";
            var row = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 12 };
            row.Children.Add(new TextBlock { Text = a.Ip, FontFamily = (Microsoft.UI.Xaml.Media.FontFamily)Application.Current.Resources["MonoFont"], VerticalAlignment = VerticalAlignment.Center, IsTextSelectionEnabled = true });
            var ip = a.Ip;
            Button? copy = null;
            copy = Ui.IconButton("", $"Copy {ip}", () => Ui.Copy(ip, copy));
            row.Children.Add(copy);
            AddressList.Children.Add(Ui.Row(a.Kind == "tailscale" ? "" : "", title, detail, row));
        }
        AddressList.Children.Add(Ui.Row("", "Port", "Devices use it with any address above; type it only if you changed it.",
            new TextBlock { Text = s.RemotePort.ToString(), FontFamily = (Microsoft.UI.Xaml.Media.FontFamily)Application.Current.Resources["MonoFont"] }));
    }

    async void OnRequirePairing(object sender, RoutedEventArgs e)
    {
        if (updating) return;
        if (!RequirePairing.IsOn)
        {
            var confirm = new ContentDialog
            {
                XamlRoot = XamlRoot,
                Title = "Let any device on this network connect?",
                Content = "Anyone on this Wi‑Fi could see and control this PC without pairing.",
                PrimaryButtonText = "Turn off pairing",
                CloseButtonText = "Cancel",
                DefaultButton = ContentDialogButton.Close,
            };
            confirming = true;
            var ok = await confirm.ShowAsync() == ContentDialogResult.Primary;
            confirming = false;
            if (!ok)
            {
                updating = true;
                RequirePairing.IsOn = true;
                updating = false;
                return;
            }
            Run(Req.Of("set", "requirePairing", false));
            return;
        }
        Run(Req.Of("set", "requirePairing", true));
    }

    void OnAllowFiles(object sender, RoutedEventArgs e)
    {
        if (!updating) Run(Req.Of("set", "allowFiles", AllowFiles.IsOn));
    }

    void OnStartAtLogin(object sender, RoutedEventArgs e)
    {
        if (!updating) Run(Req.Of("set", "startAtLogin", StartAtLogin.IsOn));
    }
}
