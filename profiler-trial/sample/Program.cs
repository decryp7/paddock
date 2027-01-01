using System;
using System.Diagnostics;
using System.Reflection;
using System.Reflection.Emit;
using System.Runtime.CompilerServices;
using System.Threading;
using System.Threading.Tasks;

public class Box<T>
{
    public T? Last;
    [MethodImpl(MethodImplOptions.NoInlining)] public void Put(T v) { Last = v; }
}

public static class Workload
{
    public static long Sink;
    public static volatile int Dummy;

    [MethodImpl(MethodImplOptions.NoInlining)] public static void A() { Sink++; }
    [MethodImpl(MethodImplOptions.NoInlining)] public static void B() { Sink += 2; }
    [MethodImpl(MethodImplOptions.NoInlining)] public static byte[] Alloc() { return new byte[128]; }
    [MethodImpl(MethodImplOptions.NoInlining)] public static void Thrower() { throw new InvalidOperationException("expected"); }

    // ---- exceptions: Outer -> Mid -> Thrower, caught in Outer; Deep(n) recursion, caught at top
    [MethodImpl(MethodImplOptions.NoInlining)] public static void ExThrower() { throw new InvalidOperationException("x"); }
    [MethodImpl(MethodImplOptions.NoInlining)] public static void ExMid() { try { ExThrower(); } finally { Sink++; } }
    [MethodImpl(MethodImplOptions.NoInlining)] public static void ExOuter() { try { ExMid(); } catch (InvalidOperationException) { Sink++; } }
    [MethodImpl(MethodImplOptions.NoInlining)] public static void Deep(int n) { if (n == 0) throw new InvalidOperationException("deep"); Deep(n - 1); Dummy++; }
    [MethodImpl(MethodImplOptions.NoInlining)] public static void DeepTop() { try { Deep(10); } catch (InvalidOperationException) { Sink++; } }

    // ---- melted methods: Tiny has NO "never inline", so a release build may melt it into its caller; TinyKept is its twin that stays a call.
    // Each result feeds the next call, so the printed sum proves that the body ran n times, whether it was melted or not.
    public static int Tiny(int x) { return x + 1; }
    [MethodImpl(MethodImplOptions.NoInlining)] public static int TinyKept(int x) { return x + 1; }
    [MethodImpl(MethodImplOptions.NoInlining)] public static int TinyRound() { int s = 0; for (int i = 0; i < 1000; i++) s = Tiny(s); return s; }
    [MethodImpl(MethodImplOptions.NoInlining)] public static int KeptRound() { int s = 0; for (int i = 0; i < 1000; i++) s = TinyKept(s); return s; }

    // ---- recursion
    [MethodImpl(MethodImplOptions.NoInlining)] public static int Fib(int n) { return n < 2 ? n : Fib(n - 1) + Fib(n - 2); }
    [MethodImpl(MethodImplOptions.NoInlining)] public static int Down(int n) { return n == 0 ? 0 : 1 + Down(n - 1); }

    // ---- async
    [MethodImpl(MethodImplOptions.NoInlining)] public static void AsyncWork() { Sink++; }
    public static async Task AsyncLoop(int n) { for (int i = 0; i < n; i++) { await Task.Yield(); AsyncWork(); } }

    // ---- time
    [MethodImpl(MethodImplOptions.NoInlining)] public static void Empty() { }
    [MethodImpl(MethodImplOptions.AggressiveInlining)] static void Spin(long ns) { long end = Stopwatch.GetTimestamp() + ns * Stopwatch.Frequency / 1_000_000_000; while (Stopwatch.GetTimestamp() < end) { } }
    [MethodImpl(MethodImplOptions.NoInlining)] public static void Busy10ms() { Spin(10_000_000); }
    [MethodImpl(MethodImplOptions.NoInlining)] public static void Busy1ms() { Spin(1_000_000); }
    [MethodImpl(MethodImplOptions.NoInlining)] public static void Busy100us() { Spin(100_000); }
    [MethodImpl(MethodImplOptions.NoInlining)] public static void Busy10us() { Spin(10_000); }
    [MethodImpl(MethodImplOptions.NoInlining)] public static void Busy1us() { Spin(1_000); }
    [MethodImpl(MethodImplOptions.NoInlining)] public static void Busy100ns() { Spin(100); }
    [MethodImpl(MethodImplOptions.NoInlining)] public static void Inner() { Spin(2_000_000); }
    [MethodImpl(MethodImplOptions.NoInlining)] public static void Outer() { Spin(5_000_000); Inner(); Inner(); Inner(); }

    static long Mix(long x, int k) { for (int i = 0; i < k; i++) x = x * 1664525 + 1013904223; return x; }
    [MethodImpl(MethodImplOptions.NoInlining)] public static long W4() { return Mix(Sink, 4); }
    [MethodImpl(MethodImplOptions.NoInlining)] public static long W16() { return Mix(Sink, 16); }
    [MethodImpl(MethodImplOptions.NoInlining)] public static long W64() { return Mix(Sink, 64); }
    [MethodImpl(MethodImplOptions.NoInlining)] public static long W256() { return Mix(Sink, 256); }
    [MethodImpl(MethodImplOptions.NoInlining)] public static long W1024() { return Mix(Sink, 1024); }

    static void Timed(string name, long calls, Action a)
    {
        long t = Stopwatch.GetTimestamp();
        a();
        long ns = Stopwatch.GetTimestamp() - t;
        Console.WriteLine($"RESULT batch {name} calls={calls} wall_ns={ns}");
    }

    static int RunTail()
    {
        var ab = AssemblyBuilder.DefineDynamicAssembly(new AssemblyName("DynTail"), AssemblyBuilderAccess.Run);
        var mb = ab.DefineDynamicModule("m");
        var tb = mb.DefineType("DynTail.T", TypeAttributes.Public | TypeAttributes.Abstract | TypeAttributes.Sealed);
        var ping = tb.DefineMethod("Ping", MethodAttributes.Public | MethodAttributes.Static, typeof(int), new[] { typeof(int) });
        var pong = tb.DefineMethod("Pong", MethodAttributes.Public | MethodAttributes.Static, typeof(int), new[] { typeof(int) });
        foreach (var (m, other) in new[] { (ping, pong), (pong, ping) })
        {
            var il = m.GetILGenerator(); var end = il.DefineLabel();
            il.Emit(OpCodes.Ldarg_0); il.Emit(OpCodes.Brfalse_S, end);
            il.Emit(OpCodes.Ldarg_0); il.Emit(OpCodes.Ldc_I4_1); il.Emit(OpCodes.Sub);
            il.Emit(OpCodes.Tailcall); il.Emit(OpCodes.Call, other); il.Emit(OpCodes.Ret);
            il.MarkLabel(end); il.Emit(OpCodes.Ldc_I4_0); il.Emit(OpCodes.Ret);
        }
        var t = tb.CreateType();
        var f = (Func<int, int>)Delegate.CreateDelegate(typeof(Func<int, int>), t.GetMethod("Ping")!);
        int r = 0;
        for (int i = 0; i < 100; i++) r += f(1000);
        return r;
    }

    public static int Main(string[] args)
    {
        string sc = args.Length > 0 ? args[0] : "basic";
        long n = args.Length > 1 ? long.Parse(args[1]) : 1_000_000;
        switch (sc)
        {
            case "basic":
                for (long i = 0; i < n; i++) A();
                for (int i = 0; i < 1000; i++) B();
                long bytes = 0;
                for (int i = 0; i < 1000; i++) bytes += Alloc().Length;
                try { Thrower(); } catch (InvalidOperationException) { }
                Console.WriteLine($"sample done A={n} B=1000 Alloc=1000 Thrower=1 sink={Sink} bytes={bytes}");
                break;
            case "exceptions": // truth: ExOuter 1000 enter/1000 leave; ExMid 1000 enter, 1000 unwound; ExThrower same; DeepTop 100 enter/leave; Deep 1100 enter, 1100 unwound
                for (int i = 0; i < 1000; i++) ExOuter();
                for (int i = 0; i < 100; i++) DeepTop();
                break;
            case "inline": // truth: Tiny = TinyKept = n calls (n a multiple of 1000)
            {
                long tiny = 0, kept = 0;
                for (long r = 0; r < n / 1000; r++) { tiny += TinyRound(); kept += KeptRound(); }
                Console.WriteLine($"RESULT inline tiny_sum={tiny} kept_sum={kept}");
                break;
            }
            case "recursion": // truth: Fib(20) makes 21891 calls; Down(3000) once = 3001 calls; Down(10000) once = 10001 calls (deeper than the 4096 shadow stack)
                Fib(20); Down(3000); Down(10000);
                break;
            case "tail": // truth: Ping+Pong 100*1001 enters, 100*1000 tailcalls, 100 leaves
                Console.WriteLine($"RESULT tail {RunTail()}");
                break;
            case "async": // truth: AsyncWork 1000; MoveNext 1001
                AsyncLoop(1000).GetAwaiter().GetResult();
                break;
            case "generic": // truth: Put 1000 (int) + 500 (string) + 300 (object) = 1800 enters in total
            {
                var bi = new Box<int>(); var bs = new Box<string>(); var bo = new Box<object>();
                for (int i = 0; i < 1000; i++) bi.Put(i);
                for (int i = 0; i < 500; i++) bs.Put("s");
                for (int i = 0; i < 300; i++) bo.Put("o");
                break;
            }
            case "threads": // arg = calls per thread; 8 threads; truth A = 8*n, B = 8*1000
            {
                var ts = new Thread[8];
                for (int k = 0; k < ts.Length; k++) { ts[k] = new Thread(() => { for (long i = 0; i < n; i++) A(); for (int i = 0; i < 1000; i++) B(); }); ts[k].Start(); }
                foreach (var t in ts) t.Join();
                break;
            }
            case "empty": // arg = calls; used to measure per-call cost
            {
                long t0 = Stopwatch.GetTimestamp();
                for (long i = 0; i < n; i++) Empty();
                Console.WriteLine($"RESULT batch Empty calls={n} wall_ns={(Stopwatch.GetTimestamp() - t0) * 1_000_000_000 / Stopwatch.Frequency}");
                break;
            }
            case "fwcalls": // framework-heavy loop: n iterations of Dictionary set + String.Concat + Math.Max; wall printed by the sample
            {
                var d = new System.Collections.Generic.Dictionary<int, int>(); long acc = 0;
                long t0 = Stopwatch.GetTimestamp();
                for (long i = 0; i < n; i++) { d[(int)(i & 255)] = (int)i; acc += string.Concat("a", "b").Length + Math.Max(1, (int)(i & 3)); }
                Console.WriteLine($"RESULT batch Fw calls={n} wall_ns={Stopwatch.GetTimestamp() - t0} acc={acc}");
                break;
            }
            case "small": // deterministic compute of growing size; calls chosen so each batch is about 100 ms unprofiled
            {
                long acc = 0;
                Timed("W4", 10_000_000, () => { for (int i = 0; i < 10_000_000; i++) acc += W4(); });
                Timed("W16", 5_000_000, () => { for (int i = 0; i < 5_000_000; i++) acc += W16(); });
                Timed("W64", 1_500_000, () => { for (int i = 0; i < 1_500_000; i++) acc += W64(); });
                Timed("W256", 400_000, () => { for (int i = 0; i < 400_000; i++) acc += W256(); });
                Timed("W1024", 100_000, () => { for (int i = 0; i < 100_000; i++) acc += W1024(); });
                Console.WriteLine("acc=" + acc);
                break;
            }
            case "busy":
                Timed("Busy10ms", 10, () => { for (int i = 0; i < 10; i++) Busy10ms(); });
                Timed("Busy1ms", 100, () => { for (int i = 0; i < 100; i++) Busy1ms(); });
                Timed("Busy100us", 1000, () => { for (int i = 0; i < 1000; i++) Busy100us(); });
                Timed("Busy10us", 10000, () => { for (int i = 0; i < 10000; i++) Busy10us(); });
                Timed("Busy1us", 100000, () => { for (int i = 0; i < 100000; i++) Busy1us(); });
                Timed("Busy100ns", 1000000, () => { for (int i = 0; i < 1000000; i++) Busy100ns(); });
                Timed("Outer", 20, () => { for (int i = 0; i < 20; i++) Outer(); });
                break;
            case "hang": // workload, then wait so the harness can signal this process
                for (long i = 0; i < n; i++) A();
                Console.WriteLine("RESULT ready"); Console.Out.Flush();
                Thread.Sleep(30000);
                break;
            case "crash":
                for (long i = 0; i < n; i++) A();
                Thread.Sleep(1200);
                Console.WriteLine("RESULT crashing"); Console.Out.Flush();
                Environment.FailFast("trial crash");
                break;
            default: { int rc = MemScenarios.Run(sc, n); if (rc >= 0) return rc; Console.WriteLine("unknown scenario"); return 2; }
        }
        Console.WriteLine($"sample done {sc}");
        return 0;
    }
}
