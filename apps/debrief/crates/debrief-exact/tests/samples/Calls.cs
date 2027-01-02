// The program that the checker counts. It plants numbers; tests/it/calls.rs holds the same numbers, written down by hand.
// C# 5 on purpose: the compiler that every Windows with .NET Framework has builds it, and so does the one of modern .NET.
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Reflection;
using System.Reflection.Emit;
using System.Runtime.CompilerServices;
using System.Threading;
using System.Threading.Tasks;

// Said here, not left to the compiler. The one of modern .NET writes this mark for /optimize-. With the one that comes with Windows, .NET
// optimised the program all the same (run 15658), and a sample without this mark does the same on a Mac.
#if UNOPTIMISED
[assembly: Debuggable(DebuggableAttribute.DebuggingModes.Default | DebuggableAttribute.DebuggingModes.DisableOptimizations)]
#endif

public class Box<T>
{
    public T Last;
    [MethodImpl(MethodImplOptions.NoInlining)] public void Put(T v) { Last = v; }
}

public struct Pair { public long First, Second; }
public struct Four { public float A, B, C, D; }

// Arguments and results in every kind of register. A hook that loses one gives another number. The control damages results on purpose, and only in
// this class: no method here gives back an object, so a damaged result can be wrong but can't hurt .NET's memory.
public static class Values
{
    [MethodImpl(MethodImplOptions.NoInlining)] public static int Ints(int a, int b, int c, int d, int e, int f, int g, int h, int i) { return a + 2 * b + 3 * c + 4 * d + 5 * e + 6 * f + 7 * g + 8 * h + 9 * i; }
    [MethodImpl(MethodImplOptions.NoInlining)] public static long Longs(long a, long b, long c, long d, long e, long f, long g) { return a + 2 * b + 3 * c + 4 * d + 5 * e + 6 * f + 7 * g; }
    [MethodImpl(MethodImplOptions.NoInlining)] public static float Floats(float a, float b, float c, float d, float e, float f, float g, float h, float i) { return a + 2 * b + 3 * c + 4 * d + 5 * e + 6 * f + 7 * g + 8 * h + 9 * i; }
    [MethodImpl(MethodImplOptions.NoInlining)] public static double Mixed(int a, double b, long c, double d, int e, double f, long g, double h, double i) { return a + 2 * b + 3 * c + 4 * d + 5 * e + 6 * f + 7 * g + 8 * h + 9 * i; }
    [MethodImpl(MethodImplOptions.NoInlining)] public static Pair Two(long x) { Pair p; p.First = x; p.Second = 3 * x; return p; }
    [MethodImpl(MethodImplOptions.NoInlining)] public static Four Floating(float x) { Four f; f.A = x; f.B = x + 1; f.C = x + 2; f.D = x + 3; return f; }
    [MethodImpl(MethodImplOptions.NoInlining)] public static decimal Money(decimal x, int n) { return x * n; }
}

public static class Checked
{
    static int wrong;
    static List<string> where = new List<string>();

    [MethodImpl(MethodImplOptions.NoInlining)] public static string Text(string a, string b) { return a + b; }

    static void Wrong(string method) { wrong++; if (!where.Contains(method)) where.Add(method); }

    /// Every result that isn't right, and every exception, is counted and named. Nothing leaves: a program that ends with an unhandled exception
    /// would leave a report on Windows.
    public static string Values(int rounds)
    {
        for (int r = 0; r < rounds; r++)
        {
            try { if (global::Values.Ints(1, 2, 3, 4, 5, 6, 7, 8, 9) != 285) Wrong("Ints"); } catch (Exception e) { Wrong("Ints:" + e.GetType().Name); }
            try { if (global::Values.Longs(1L << 33, 2L << 33, 3L << 33, 4L << 33, 5L << 33, 6L << 33, 7L << 33) != 1202590842880L) Wrong("Longs"); } catch (Exception e) { Wrong("Longs:" + e.GetType().Name); }
            try { if (global::Values.Floats(1.5f, 2.5f, 3.5f, 4.5f, 5.5f, 6.5f, 7.5f, 8.5f, 9.5f) != 307.5f) Wrong("Floats"); } catch (Exception e) { Wrong("Floats:" + e.GetType().Name); }
            try { if (global::Values.Mixed(1, 2.25, 3, 4.25, 5, 6.25, 7, 8.25, 9.25) != 292.25) Wrong("Mixed"); } catch (Exception e) { Wrong("Mixed:" + e.GetType().Name); }
            try { Pair p = global::Values.Two(1L << 40); if (p.First != 1099511627776L || p.Second != 3298534883328L) Wrong("Two"); } catch (Exception e) { Wrong("Two:" + e.GetType().Name); }
            try { Four f = global::Values.Floating(1.5f); if (f.A != 1.5f || f.B != 2.5f || f.C != 3.5f || f.D != 4.5f) Wrong("Floating"); } catch (Exception e) { Wrong("Floating:" + e.GetType().Name); }
            try { if (global::Values.Money(1.1m, 3) != 3.3m) Wrong("Money"); } catch (Exception e) { Wrong("Money:" + e.GetType().Name); }
            try { if (Text("ab", "cd") != "abcd") Wrong("Text"); } catch (Exception e) { Wrong("Text:" + e.GetType().Name); }
        }
        return wrong + (wrong == 0 ? "" : " in " + string.Join(", ", where));
    }
}

public static class Workload
{
    public static long Sink;

    [MethodImpl(MethodImplOptions.NoInlining)] public static void A() { Sink++; }
    [MethodImpl(MethodImplOptions.NoInlining)] public static void B() { Sink += 2; }
    [MethodImpl(MethodImplOptions.NoInlining)] public static void Empty() { }

    [MethodImpl(MethodImplOptions.NoInlining)] public static void ExThrower() { throw new InvalidOperationException("x"); }
    [MethodImpl(MethodImplOptions.NoInlining)] public static void ExMid() { try { ExThrower(); } finally { Sink++; } }
    [MethodImpl(MethodImplOptions.NoInlining)] public static void ExOuter() { try { ExMid(); } catch (InvalidOperationException) { Sink++; } }
    [MethodImpl(MethodImplOptions.NoInlining)] public static void Deep(int n) { if (n == 0) throw new InvalidOperationException("deep"); Deep(n - 1); Sink++; }
    [MethodImpl(MethodImplOptions.NoInlining)] public static void DeepTop() { try { Deep(10); } catch (InvalidOperationException) { Sink++; } }

    [MethodImpl(MethodImplOptions.NoInlining)] public static int Fib(int n) { return n < 2 ? n : Fib(n - 1) + Fib(n - 2); }
    [MethodImpl(MethodImplOptions.NoInlining)] public static int Down(int n) { return n == 0 ? 0 : 1 + Down(n - 1); }

    [MethodImpl(MethodImplOptions.NoInlining)] public static void Over(int x) { Sink += x; }
    [MethodImpl(MethodImplOptions.NoInlining)] public static void Over(string x) { Sink += x.Length; }

    [MethodImpl(MethodImplOptions.NoInlining)] public static void AsyncWork() { Sink++; }
    public static async Task AsyncLoop(int n) { for (int i = 0; i < n; i++) { await Task.Yield(); AsyncWork(); } }

    // ---- small methods: Tiny has no mark, so an optimised build may melt it into its caller; TinyKept is its twin that stays a call.
    // Each result feeds the next call, so the printed sum proves that the body ran n times, whether it was melted or not.
    public static int Tiny(int x) { return x + 1; }
    [MethodImpl(MethodImplOptions.NoInlining)] public static int TinyKept(int x) { return x + 1; }
    [MethodImpl(MethodImplOptions.NoInlining)] public static int TinyRound() { int s = 0; for (int i = 0; i < 1000; i++) s = Tiny(s); return s; }
    [MethodImpl(MethodImplOptions.NoInlining)] public static int KeptRound() { int s = 0; for (int i = 0; i < 1000; i++) s = TinyKept(s); return s; }

    // ---- time. No method below ends with a call: the compiler may make the last call a tail call, and the method's time would then end before the
    // work starts. One tick more: the first tick has partly passed already, and the work must never be shorter than planted.
    static long Ticks(long ns) { return ns * Stopwatch.Frequency / 1000000000L; }
    static long Nanoseconds(long ticks) { return ticks * 1000000000L / Stopwatch.Frequency; }
    static void Spin(long ns) { long end = Stopwatch.GetTimestamp() + Ticks(ns) + 1; while (Stopwatch.GetTimestamp() < end) { } }
    [MethodImpl(MethodImplOptions.NoInlining)] public static void Busy10ms() { Spin(10000000); Sink++; }
    [MethodImpl(MethodImplOptions.NoInlining)] public static void Busy1ms() { Spin(1000000); Sink++; }
    [MethodImpl(MethodImplOptions.NoInlining)] public static void Busy100us() { Spin(100000); Sink++; }
    [MethodImpl(MethodImplOptions.NoInlining)] public static void Busy10us() { Spin(10000); Sink++; }
    [MethodImpl(MethodImplOptions.NoInlining)] public static void Inner() { Spin(2000000); Sink++; }
    [MethodImpl(MethodImplOptions.NoInlining)] public static void Outer() { Spin(5000000); Inner(); Inner(); Inner(); Sink++; }

    static void Timed(string name, Action a)
    {
        long t = Stopwatch.GetTimestamp();
        a();
        Console.WriteLine("batch " + name + " " + Nanoseconds(Stopwatch.GetTimestamp() - t));
    }

    static int Tail()
    {
        AssemblyBuilder ab = AssemblyBuilder.DefineDynamicAssembly(new AssemblyName("DynTail"), AssemblyBuilderAccess.Run);
        TypeBuilder tb = ab.DefineDynamicModule("m").DefineType("DynTail.T", TypeAttributes.Public | TypeAttributes.Abstract | TypeAttributes.Sealed);
        MethodAttributes open = MethodAttributes.Public | MethodAttributes.Static;
        MethodBuilder ping = tb.DefineMethod("Ping", open, typeof(int), new Type[] { typeof(int) });
        MethodBuilder pong = tb.DefineMethod("Pong", open, typeof(int), new Type[] { typeof(int) });
        EndsWithTheOther(ping, pong);
        EndsWithTheOther(pong, ping);
        Func<int, int> f = (Func<int, int>)Delegate.CreateDelegate(typeof(Func<int, int>), tb.CreateType().GetMethod("Ping"));
        int r = 0;
        for (int i = 0; i < 100; i++) r += f(1000);
        return r;
    }
    static void EndsWithTheOther(MethodBuilder m, MethodBuilder other)
    {
        ILGenerator il = m.GetILGenerator();
        Label end = il.DefineLabel();
        il.Emit(OpCodes.Ldarg_0); il.Emit(OpCodes.Brfalse_S, end);
        il.Emit(OpCodes.Ldarg_0); il.Emit(OpCodes.Ldc_I4_1); il.Emit(OpCodes.Sub);
        il.Emit(OpCodes.Tailcall); il.Emit(OpCodes.Call, other); il.Emit(OpCodes.Ret);
        il.MarkLabel(end); il.Emit(OpCodes.Ldc_I4_0); il.Emit(OpCodes.Ret);
    }

    // An exception that nobody catches is a crash, and Windows keeps a report of it. So none leaves here; 4 says that there was one.
    public static int Main(string[] args)
    {
        try { return Chosen(args); }
        catch (Exception e) { Console.Error.WriteLine("stopped by " + e.GetType().Name); return 4; }
    }

    static int Chosen(string[] args)
    {
        string what = args[0];
        long n = args.Length > 1 ? long.Parse(args[1]) : 0;
        switch (what)
        {
            case "basic": // A = n, B = 1000
                for (long i = 0; i < n; i++) A();
                for (int i = 0; i < 1000; i++) B();
                break;
            case "exceptions": // ExOuter 1000 returned; ExMid, ExThrower 1000 unwound; DeepTop 100 returned; Deep 1100 unwound
                for (int i = 0; i < 1000; i++) ExOuter();
                for (int i = 0; i < 100; i++) DeepTop();
                break;
            case "threads": // 8 threads: A = 8 n, B = 8000
            {
                Thread[] ts = new Thread[8];
                for (int k = 0; k < ts.Length; k++) { ts[k] = new Thread(delegate() { for (long i = 0; i < n; i++) A(); for (int i = 0; i < 1000; i++) B(); }); ts[k].Start(); }
                foreach (Thread t in ts) t.Join();
                break;
            }
            case "manythreads": // n threads, one after the other: A = n
                for (long k = 0; k < n; k++) { Thread t = new Thread(A); t.Start(); t.Join(); }
                break;
            case "tail": // Ping and Pong: 100 * 1001 entered, 100 * 1000 ended by a tail call, 100 returned
                Tail();
                break;
            case "recursion": // Fib(20) makes 21891 calls; Down(3000) 3001; Down(10000) 10001, deeper than the library's stack
                Fib(20); Down(3000); Down(10000);
                break;
            case "names": // Over(int) 300, Over(string) 500, Put 1000 on int and 400 on long
            {
                for (int i = 0; i < 300; i++) Over(i);
                for (int i = 0; i < 500; i++) Over("s");
                Box<int> bi = new Box<int>(); Box<long> bl = new Box<long>();
                for (int i = 0; i < 1000; i++) bi.Put(i);
                for (int i = 0; i < 400; i++) bl.Put(i);
                break;
            }
            case "async": // AsyncWork 1000
                AsyncLoop(1000).GetAwaiter().GetResult();
                break;
            case "precompiled": // Uri.CheckHostName 1000: a method of .NET's own, compiled ahead
                for (int i = 0; i < 1000; i++) if (Uri.CheckHostName("example.org") != UriHostNameType.Dns) return 3;
                break;
            case "throws":
                throw new InvalidOperationException();
            case "values":
                Console.WriteLine("wrong " + Checked.Values((int)n));
                break;
            case "itself": // how this file runs here; tests/it/sample.rs compares it with what the tests rely on
            {
                object[] marks = typeof(Workload).Assembly.GetCustomAttributes(typeof(DebuggableAttribute), false);
                Console.WriteLine("optimising " + (marks.Length == 1 && ((DebuggableAttribute)marks[0]).IsJITOptimizerDisabled ? "off" : "on"));
                Console.WriteLine("clock a second has " + Nanoseconds(Stopwatch.Frequency) + " ns, and its ticks come out " + (Ticks(1000000000L) == Stopwatch.Frequency ? "right" : "wrong"));
                Console.WriteLine("bits " + 8 * IntPtr.Size);
                break;
            }
            case "small": // Tiny = TinyKept = n, a multiple of 1000
            {
                long tiny = 0, kept = 0;
                for (long r = 0; r < n / 1000; r++) { tiny += TinyRound(); kept += KeptRound(); }
                Console.WriteLine("ran " + tiny + " " + kept);
                break;
            }
            case "busy": // 100 ms each; Outer 20 * 11 = 220 ms, 120 of them in Inner
                Timed("Busy10ms", delegate { for (int i = 0; i < 10; i++) Busy10ms(); });
                Timed("Busy1ms", delegate { for (int i = 0; i < 100; i++) Busy1ms(); });
                Timed("Busy100us", delegate { for (int i = 0; i < 1000; i++) Busy100us(); });
                Timed("Busy10us", delegate { for (int i = 0; i < 10000; i++) Busy10us(); });
                Timed("Outer", delegate { for (int i = 0; i < 20; i++) Outer(); });
                break;
            case "empty": // what a call costs
                Timed("Empty", delegate { for (long i = 0; i < n; i++) Empty(); });
                break;
            case "crash": // A = n, and then a hard end
                for (long i = 0; i < n; i++) A();
                Thread.Sleep(2500);
                Process.GetCurrentProcess().Kill();
                Thread.Sleep(Timeout.Infinite);
                break;
            default:
                if (!Memory.Run(what, n)) return 2;
                break;
        }
        Console.WriteLine("done " + what + " " + 8 * IntPtr.Size + "-bit " + Environment.Version);
        return 0;
    }
}
