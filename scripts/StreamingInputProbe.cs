using System;
using System.Collections.Generic;
using System.ComponentModel;
using System.Diagnostics;
using System.Drawing;
using System.Runtime.InteropServices;
using System.Threading;
using System.Windows.Forms;

public sealed class StreamingInputProbe : NativeWindow, IDisposable
{
    private const ushort FirstKey = 0x77; // F8
    private const ushort SecondKey = 0x78; // F9
    private const int HotKeyMessage = 0x0312;
    private static readonly Color FirstColor = Color.FromArgb(25, 179, 218);
    private static readonly Color SecondColor = Color.FromArgb(224, 55, 150);
    private readonly List<Form> patches = new List<Form>();
    private bool firstRegistered;
    private bool secondRegistered;

    public StreamingInputProbe()
    {
        CreateHandle(new CreateParams { Parent = new IntPtr(-3) }); // HWND_MESSAGE
        try
        {
            firstRegistered = RegisterHotKey(Handle, 1, 0x4000, FirstKey);
            secondRegistered = RegisterHotKey(Handle, 2, 0x4000, SecondKey);
            if (!firstRegistered || !secondRegistered)
                throw new Win32Exception(Marshal.GetLastWin32Error(), "Could not register F8 and F9 on the streaming host");

            foreach (Screen screen in Screen.AllScreens)
            {
                Rectangle area = screen.Bounds;
                var patch = new MarkerForm
                {
                    FormBorderStyle = FormBorderStyle.None,
                    StartPosition = FormStartPosition.Manual,
                    ShowInTaskbar = false,
                    TopMost = true,
                    BackColor = FirstColor,
                    Bounds = new Rectangle(area.Left + area.Width / 12, area.Top + area.Height / 12,
                        area.Width / 3, area.Height / 3),
                };
                patches.Add(patch);
                patch.Show();
            }
        }
        catch
        {
            Dispose();
            throw;
        }
    }

    protected override void WndProc(ref Message message)
    {
        if (message.Msg == HotKeyMessage && (message.WParam == new IntPtr(1) || message.WParam == new IntPtr(2)))
        {
            Color next = message.WParam == new IntPtr(1) ? FirstColor : SecondColor;
            foreach (Form patch in patches)
            {
                patch.BackColor = next;
                patch.Update();
            }
            return;
        }
        base.WndProc(ref message);
    }

    public void Dispose()
    {
        foreach (Form patch in patches)
            patch.Dispose();
        patches.Clear();
        if (firstRegistered) UnregisterHotKey(Handle, 1);
        if (secondRegistered) UnregisterHotKey(Handle, 2);
        firstRegistered = secondRegistered = false;
        if (Handle != IntPtr.Zero) DestroyHandle();
    }

    private sealed class MarkerForm : Form
    {
        protected override bool ShowWithoutActivation { get { return true; } }
    }

    private static Rectangle ClientRectangle(IntPtr window)
    {
        NativeRect client;
        Point origin = Point.Empty;
        if (!GetClientRect(window, out client) || !ClientToScreen(window, ref origin))
            throw new InvalidOperationException("The streaming receiver window is unavailable");
        return new Rectangle(origin.X, origin.Y, client.Right, client.Bottom);
    }

    public static void PositionLoopbackReceiver(IntPtr window)
    {
        Rectangle screen = Screen.FromHandle(window).Bounds;
        int width = screen.Width / 2;
        int height = screen.Height / 2;
        if (!SetWindowPos(window, IntPtr.Zero, screen.Right - width, screen.Bottom - height, width, height, 0x14))
            throw new Win32Exception(Marshal.GetLastWin32Error(), "Could not position the loopback receiver");
    }

    public static double?[] Measure(IntPtr window, int samples, int timeoutMs, StreamingInputProbe localTarget)
    {
        Rectangle receiver = ClientRectangle(window);
        if (receiver.Width < 160 || receiver.Height < 90 || !SystemInformation.VirtualScreen.Contains(receiver))
            throw new InvalidOperationException("The entire receiver client area must be visible");
        if (localTarget != null)
        {
            foreach (Form patch in localTarget.patches)
                if (receiver.IntersectsWith(patch.Bounds))
                    throw new InvalidOperationException("The source marker overlaps the loopback receiver");
        }

        using (var image = new Bitmap(receiver.Width, receiver.Height))
        using (Graphics capture = Graphics.FromImage(image))
        {
            var points = new List<Point>();
            var baseline = Stopwatch.StartNew();
            SendKey(window, FirstKey, localTarget != null);
            while (baseline.ElapsedMilliseconds < timeoutMs)
            {
                Application.DoEvents();
                capture.CopyFromScreen(receiver.Location, Point.Empty, receiver.Size);
                points.Clear();
                int stepX = Math.Max(1, receiver.Width / 64);
                int stepY = Math.Max(1, receiver.Height / 36);
                for (int y = stepY / 2; y < receiver.Height / 2; y += stepY)
                for (int x = stepX / 2; x < receiver.Width / 2; x += stepX)
                    if (Near(image.GetPixel(x, y), FirstColor)) points.Add(new Point(x, y));
                if (points.Count >= 12) break;
                Thread.Sleep(5);
            }
            if (points.Count < 12)
                throw new InvalidOperationException("The host marker was not found in the upper-left of the received video");

            var results = new List<double?>(samples);
            for (int index = 0; index < samples; index++)
            {
                if (ClientRectangle(window) != receiver)
                    throw new InvalidOperationException("The receiver moved during the measurement");
                Color previous = index % 2 == 0 ? FirstColor : SecondColor;
                Color expected = index % 2 == 0 ? SecondColor : FirstColor;
                ushort key = index % 2 == 0 ? SecondKey : FirstKey;

                // Confirm the old frame before each timed input so a delayed frame cannot count as the next sample.
                capture.CopyFromScreen(receiver.Location, Point.Empty, receiver.Size);
                if (!Matches(image, points, previous))
                    throw new InvalidOperationException("The host marker changed before the next test key");

                var timer = Stopwatch.StartNew();
                SendKey(window, key, localTarget != null);
                double? elapsed = null;
                while (timer.ElapsedMilliseconds < timeoutMs)
                {
                    Application.DoEvents();
                    capture.CopyFromScreen(receiver.Location, Point.Empty, receiver.Size);
                    if (Matches(image, points, expected))
                    {
                        elapsed = Math.Round(timer.Elapsed.TotalMilliseconds, 1);
                        break;
                    }
                    Thread.Sleep(5);
                }
                results.Add(elapsed);
                if (!elapsed.HasValue) break;
                Thread.Sleep(43 + (index * 17) % 29);
            }
            return results.ToArray();
        }
    }

    private static bool Near(Color actual, Color expected)
    {
        const int tolerance = 40;
        return Math.Abs(actual.R - expected.R) < tolerance && Math.Abs(actual.G - expected.G) < tolerance
            && Math.Abs(actual.B - expected.B) < tolerance;
    }

    private static bool Matches(Bitmap image, List<Point> points, Color expected)
    {
        int count = 0;
        foreach (Point point in points)
            if (Near(image.GetPixel(point.X, point.Y), expected)) count++;
        return count * 4 >= points.Count * 3;
    }

    private static void SendKey(IntPtr window, ushort key, bool loopback)
    {
        if (loopback)
        {
            // Window messages reach SDL without hitting the local host hotkey before Moonlight transmits them.
            int keyData = 1 | ((int)MapVirtualKey(key, 0) << 16);
            if (!PostMessage(window, 0x0100, new IntPtr(key), new IntPtr(keyData)) ||
                !PostMessage(window, 0x0101, new IntPtr(key), new IntPtr(keyData | unchecked((int)0xc0000000))))
                throw new Win32Exception(Marshal.GetLastWin32Error(), "Could not send the test key to the loopback receiver");
            return;
        }

        if (GetForegroundWindow() != window)
            throw new InvalidOperationException("The streaming receiver must stay in the foreground");
        var inputs = new[]
        {
            new Input { Type = 1, Value = new InputValue { Keyboard = new KeyboardInput { VirtualKey = key } } },
            new Input { Type = 1, Value = new InputValue { Keyboard = new KeyboardInput { VirtualKey = key, Flags = 2 } } },
        };
        if (SendInput((uint)inputs.Length, inputs, Marshal.SizeOf(typeof(Input))) != inputs.Length)
            throw new Win32Exception(Marshal.GetLastWin32Error(), "Could not send the test key to the foreground receiver");
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct NativeRect { public int Left, Top, Right, Bottom; }
    [StructLayout(LayoutKind.Sequential)]
    private struct Input { public uint Type; public InputValue Value; }
    [StructLayout(LayoutKind.Explicit)]
    private struct InputValue
    {
        [FieldOffset(0)] public KeyboardInput Keyboard;
        [FieldOffset(0)] public MouseInput Mouse;
    }
    [StructLayout(LayoutKind.Sequential)]
    private struct KeyboardInput
    {
        public ushort VirtualKey, Scan;
        public uint Flags, Time;
        public IntPtr ExtraInfo;
    }
    [StructLayout(LayoutKind.Sequential)]
    private struct MouseInput
    {
        public int X, Y;
        public uint MouseData, Flags, Time;
        public IntPtr ExtraInfo;
    }

    [DllImport("user32.dll", SetLastError = true)] private static extern bool RegisterHotKey(IntPtr window, int id, uint modifiers, uint virtualKey);
    [DllImport("user32.dll")] private static extern bool UnregisterHotKey(IntPtr window, int id);
    [DllImport("user32.dll")] private static extern bool GetClientRect(IntPtr window, out NativeRect rectangle);
    [DllImport("user32.dll")] private static extern bool ClientToScreen(IntPtr window, ref Point point);
    [DllImport("user32.dll")] private static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll", SetLastError = true)] private static extern bool SetWindowPos(IntPtr window, IntPtr insertAfter, int x, int y, int width, int height, uint flags);
    [DllImport("user32.dll", SetLastError = true)] private static extern bool PostMessage(IntPtr window, uint message, IntPtr wParam, IntPtr lParam);
    [DllImport("user32.dll")] private static extern uint MapVirtualKey(uint code, uint mapType);
    [DllImport("user32.dll", SetLastError = true)] private static extern uint SendInput(uint count, [In] Input[] inputs, int size);
}
