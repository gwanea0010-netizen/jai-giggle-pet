// Compiled replacement for system/monitor.ps1 (~25 MB RAM instead of ~85 MB for PowerShell).
// Prints one JSON line every ~1.5s describing what the PC is doing:
//   peak   - current output audio level (0..1) of the default speakers/headphones
//   mic    - true while any app is using the microphone (calls, voice typing)
//   fgProc - process name of the foreground window, fgTitle - its title
//   media  - title of a browser/Spotify window that looks like music or video
//   url    - address bar of the foreground Chrome/Edge window, only when GIGGLES_WANT_URL=1
// Everything stays on this machine; the pet only reads it from stdout.
using System;
using System.Diagnostics;
using System.Globalization;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.RegularExpressions;
using System.Threading;
using Microsoft.Win32;

[ComImport, Guid("BCDE0395-E52F-467C-8E3D-C4579291692E")]
class MMDeviceEnumeratorCom {}

[Guid("A95664D2-9614-4F35-A746-DE8DB63617E6"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
interface IMMDeviceEnumerator {
  int NotUsed_EnumAudioEndpoints();
  [PreserveSig] int GetDefaultAudioEndpoint(int dataFlow, int role, out IMMDevice device);
}

[Guid("D666063F-1587-4E43-81F1-B948E807363F"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
interface IMMDevice {
  [PreserveSig] int Activate(ref Guid iid, int clsCtx, IntPtr activationParams, [MarshalAs(UnmanagedType.IUnknown)] out object iface);
}

[Guid("C02216F6-8C67-4B5B-9D00-D008E73E0064"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
interface IAudioMeterInformation {
  [PreserveSig] int GetPeakValue(out float peak);
}

static class PetMonitor
{
  static readonly string[] Browsers = { "chrome", "msedge", "firefox", "brave", "opera", "vivaldi", "Spotify" };
  static readonly Regex MediaRx = new Regex("YouTube|Spotify|SoundCloud|JioSaavn|Gaana|Wynk|Apple Music|Amazon Music|Hungama");
  const string MicRoot = @"Software\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\microphone";

  static IAudioMeterInformation meter;
  static int uses;

  static float Peak()
  {
    try {
      // Re-acquire now and then so a changed default device is picked up.
      if (meter == null || ++uses > 40) {
        uses = 0;
        var en = (IMMDeviceEnumerator)(new MMDeviceEnumeratorCom());
        IMMDevice dev;
        if (en.GetDefaultAudioEndpoint(0, 1, out dev) != 0) return 0;
        Guid iid = typeof(IAudioMeterInformation).GUID;
        object o;
        dev.Activate(ref iid, 23, IntPtr.Zero, out o);
        meter = (IAudioMeterInformation)o;
      }
      float p;
      meter.GetPeakValue(out p);
      return p;
    } catch { meter = null; return 0; }
  }

  [DllImport("user32.dll")] static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);

  static string[] Foreground()
  {
    try {
      IntPtr h = GetForegroundWindow();
      var sb = new StringBuilder(512);
      GetWindowText(h, sb, sb.Capacity);
      uint pid;
      GetWindowThreadProcessId(h, out pid);
      using (var p = Process.GetProcessById((int)pid))
        return new[] { p.ProcessName, sb.ToString(), h.ToInt64().ToString() };
    } catch { return new[] { "", "", "0" }; }
  }

  static bool MicInUse()
  {
    foreach (var path in new[] { MicRoot, MicRoot + @"\NonPackaged" }) {
      try {
        using (var root = Registry.CurrentUser.OpenSubKey(path)) {
          if (root == null) continue;
          foreach (var name in root.GetSubKeyNames()) {
            using (var k = root.OpenSubKey(name)) {
              if (k == null) continue;
              long start = Convert.ToInt64(k.GetValue("LastUsedTimeStart", 0L));
              long stop = Convert.ToInt64(k.GetValue("LastUsedTimeStop", 0L));
              if (start > 0 && stop == 0) return true;
            }
          }
        }
      } catch { }
    }
    return false;
  }

  static string Media()
  {
    string found = "";
    foreach (var name in Browsers) {
      foreach (var p in Process.GetProcessesByName(name)) {
        try {
          if (found == "") {
            string t = p.MainWindowTitle;
            if (!string.IsNullOrEmpty(t)) {
              if (name == "Spotify" ? !t.StartsWith("Spotify") : MediaRx.IsMatch(t)) found = t;
            }
          }
        } catch { }
        p.Dispose();
      }
      if (found != "") break;
    }
    return found;
  }

  // Kept in its own non-inlined method so UI Automation is only loaded when the URL is wanted.
  static string urlHwnd = "0";
  static object urlEl;
  [MethodImpl(MethodImplOptions.NoInlining)]
  static string BrowserUrl(string hwnd)
  {
    try {
      var el = urlEl as System.Windows.Automation.AutomationElement;
      if (urlHwnd != hwnd || el == null) {
        var root = System.Windows.Automation.AutomationElement.FromHandle(new IntPtr(long.Parse(hwnd)));
        var cond = new System.Windows.Automation.PropertyCondition(
          System.Windows.Automation.AutomationElement.ControlTypeProperty,
          System.Windows.Automation.ControlType.Edit);
        el = root.FindFirst(System.Windows.Automation.TreeScope.Descendants, cond);
        urlEl = el;
        urlHwnd = hwnd;
      }
      if (el != null) {
        var vp = (System.Windows.Automation.ValuePattern)el.GetCurrentPattern(System.Windows.Automation.ValuePattern.Pattern);
        return vp.Current.Value ?? "";
      }
    } catch { urlEl = null; }
    return "";
  }

  static string Json(string s)
  {
    var sb = new StringBuilder("\"");
    foreach (char c in s ?? "") {
      if (c == '"' || c == '\\') sb.Append('\\').Append(c);
      else if (c < 0x20) sb.AppendFormat("\\u{0:x4}", (int)c);
      else sb.Append(c);
    }
    return sb.Append('"').ToString();
  }

  static void Main()
  {
    bool wantUrl = Environment.GetEnvironmentVariable("GIGGLES_WANT_URL") == "1";
    var stdout = new System.IO.StreamWriter(Console.OpenStandardOutput(), new UTF8Encoding(false));
    string media = "";
    for (int tick = 0; ; tick++) {
      float peak = Peak();
      string[] fg = Foreground();
      bool mic = MicInUse();
      string url = "";
      string fgLower = fg[0].ToLowerInvariant();
      if (wantUrl && (fgLower == "chrome" || fgLower == "msedge")) url = BrowserUrl(fg[2]);
      if (tick % 3 == 0) media = Media();

      string line = "{\"peak\":" + Math.Round(peak, 3).ToString(CultureInfo.InvariantCulture)
        + ",\"mic\":" + (mic ? "true" : "false")
        + ",\"fgProc\":" + Json(fg[0]) + ",\"fgTitle\":" + Json(fg[1])
        + ",\"media\":" + Json(media) + ",\"url\":" + Json(url) + "}";
      try {
        stdout.WriteLine(line);
        stdout.Flush();
      } catch { return; } // the pet closed the pipe: quit with it
      Thread.Sleep(1500);
    }
  }
}
