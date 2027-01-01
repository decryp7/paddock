// C# 5 compatible on purpose: compiled on the Windows runner by the .NET Framework's own csc.exe (no SDK, no download).
using System;
using System.Diagnostics;
using System.Runtime.CompilerServices;
using System.Threading;

public static class Workload
{
    public static long Sink;
    [MethodImpl(MethodImplOptions.NoInlining)] public static void A() { Sink++; }
    [MethodImpl(MethodImplOptions.NoInlining)] public static void B() { Sink += 2; }
    [MethodImpl(MethodImplOptions.NoInlining)] public static void ExThrower() { throw new InvalidOperationException("x"); }
    [MethodImpl(MethodImplOptions.NoInlining)] public static void ExMid() { try { ExThrower(); } finally { Sink++; } }
    [MethodImpl(MethodImplOptions.NoInlining)] public static void ExOuter() { try { ExMid(); } catch (InvalidOperationException) { Sink++; } }

    // No method below ends with a call: the JIT may make the last call a tail call, and the method's time would then end before the work starts.
    static void Spin(long ns) { long end = Stopwatch.GetTimestamp() + ns * Stopwatch.Frequency / 1000000000L; while (Stopwatch.GetTimestamp() < end) { } }
    [MethodImpl(MethodImplOptions.NoInlining)] public static void Busy10ms() { Spin(10000000); Sink++; }
    [MethodImpl(MethodImplOptions.NoInlining)] public static void Busy1ms() { Spin(1000000); Sink++; }
    [MethodImpl(MethodImplOptions.NoInlining)] public static void Busy100us() { Spin(100000); Sink++; }
    [MethodImpl(MethodImplOptions.NoInlining)] public static void Busy10us() { Spin(10000); Sink++; }
    [MethodImpl(MethodImplOptions.NoInlining)] public static void Inner() { Spin(2000000); Sink++; }
    [MethodImpl(MethodImplOptions.NoInlining)] public static void Outer() { Spin(5000000); Inner(); Inner(); Inner(); Sink++; }
    [MethodImpl(MethodImplOptions.NoInlining)] public static void Empty() { }

    // ---- melted methods: Tiny has NO "never inline", so a release build may melt it into its caller; TinyKept is its twin that stays a call.
    // Each result feeds the next call, so the printed sum proves that the body ran n times, whether it was melted or not.
    public static int Tiny(int x) { return x + 1; }
    [MethodImpl(MethodImplOptions.NoInlining)] public static int TinyKept(int x) { return x + 1; }
    [MethodImpl(MethodImplOptions.NoInlining)] public static int TinyRound() { int s = 0; for (int i = 0; i < 1000; i++) s = Tiny(s); return s; }
    [MethodImpl(MethodImplOptions.NoInlining)] public static int KeptRound() { int s = 0; for (int i = 0; i < 1000; i++) s = TinyKept(s); return s; }

    static void Timed(string name, long calls, Action a)
    {
        long t = Stopwatch.GetTimestamp();
        a();
        Console.WriteLine("RESULT batch " + name + " calls=" + calls + " wall_ns=" + ((Stopwatch.GetTimestamp() - t) * 1000000000L / Stopwatch.Frequency));
    }

    public static int Main(string[] args)
    {
        string sc = args.Length > 0 ? args[0] : "basic";
        long n = args.Length > 1 ? long.Parse(args[1]) : 1000000;
        if (sc == "basic")
        {   // truth: A=n, B=1000
            for (long i = 0; i < n; i++) A();
            for (int i = 0; i < 1000; i++) B();
        }
        else if (sc == "exceptions")
        {   // truth: ExOuter 1000 enter/leave; ExMid and ExThrower 1000 enter, 0 leave, 1000 unwound
            for (int i = 0; i < 1000; i++) ExOuter();
        }
        else if (sc == "threads")
        {   // truth: A=8*n, B=8000
            Thread[] ts = new Thread[8];
            for (int k = 0; k < ts.Length; k++)
            {
                ts[k] = new Thread(delegate () { for (long i = 0; i < n; i++) A(); for (int i = 0; i < 1000; i++) B(); });
                ts[k].Start();
            }
            foreach (Thread t in ts) t.Join();
        }
        else if (sc == "busy")
        {   // truth: each Busy* method totals 100 ms inclusive; Outer x20 = 20 * 11 ms = 220 ms inclusive, 100 ms exclusive
            Timed("Busy10ms", 10, delegate { for (int i = 0; i < 10; i++) Busy10ms(); });
            Timed("Busy1ms", 100, delegate { for (int i = 0; i < 100; i++) Busy1ms(); });
            Timed("Busy100us", 1000, delegate { for (int i = 0; i < 1000; i++) Busy100us(); });
            Timed("Busy10us", 10000, delegate { for (int i = 0; i < 10000; i++) Busy10us(); });
            Timed("Outer", 20, delegate { for (int i = 0; i < 20; i++) Outer(); });
        }
        else if (sc == "inline")
        {   // truth: Tiny = TinyKept = n calls (n a multiple of 1000)
            long tiny = 0, kept = 0;
            for (long r = 0; r < n / 1000; r++) { tiny += TinyRound(); kept += KeptRound(); }
            Console.WriteLine("RESULT inline tiny_sum=" + tiny + " kept_sum=" + kept);
        }
        else if (sc == "empty")
        {
            long t0 = Stopwatch.GetTimestamp();
            for (long i = 0; i < n; i++) Empty();
            Console.WriteLine("RESULT batch Empty calls=" + n + " wall_ns=" + ((Stopwatch.GetTimestamp() - t0) * 1000000000L / Stopwatch.Frequency));
        }
        else if (!MemScenarios.Run(sc, n)) { Console.WriteLine("unknown scenario"); return 2; }
        Console.WriteLine("sample done " + sc + " clr=" + Environment.Version + " ptr=" + IntPtr.Size);
        return 0;
    }
}
