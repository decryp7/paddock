using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Runtime;
using System.Runtime.CompilerServices;
using System.Threading;

public class TA { public long X; }
public class TB { public long X; }
public class TC { public long X; }
public class TD { public long X; }
public class Holder { public int N = 7; public TA RefA = new(); public long L = 3; public TB RefB = new(); public TC RefC = new(); public object? Anon; public TD[] Items = new TD[] { new TD(), new TD(), new TD() }; }
public class Base { public TA BaseRef = new(); }
public class Derived : Base { public TB DerivedRef = new(); }
public static class Roots { public static Holder? H; public static Derived? D; }
public class Slot { public long X; }
public class Small { public int A, B; public Small(int a) { A = a; } }
public class Gen<T> { public T? V; }
public class ByA { public long X; }
public class ByB { public long X; public long Y; }
public class ThreadObj { public long X; }
public class Live { public long X; }
public class Tracked { public long X; public Tracked(long x) { X = x; } }
public class Churn { public long X; }
public class StaticLeak { public long X; }
public class EventSub { public long X; public void OnTick() { X++; } }
public class CacheEntry { public long X; }
public class BoundedEntry { public long X; }
public class TimerHolder { public long X; }

public static class Prof
{
    public static string? Out => Environment.GetEnvironmentVariable("PROF_OUT");

    /// Asks the profiler for a heap snapshot (forced full GC) and waits until it has answered.
    public static long Snapshot(string label, string types = "")
    {
        var o = Out; if (o == null || o.Length == 0 || !(Environment.GetEnvironmentVariable("PROF_MEM") ?? "").Contains("heap")) return -1;
        long t = Stopwatch.GetTimestamp();
        File.WriteAllText(o + ".heap", label + "|" + types + "\n");
        var end = DateTime.UtcNow.AddSeconds(120);
        while (File.Exists(o + ".heap")) { if (DateTime.UtcNow > end) throw new TimeoutException("snapshot"); Thread.Sleep(1); }
        return Stopwatch.GetTimestamp() - t;
    }

    public static void MemPoint(string label)
    {
        var gi = GC.GetGCMemoryInfo(GCKind.Any);
        var gens = gi.GenerationInfo;
        var bg = GC.GetGCMemoryInfo(GCKind.Background);
        var p = Process.GetCurrentProcess();
        Console.WriteLine($"RESULT mem label={label} rss={p.WorkingSet64} peak_rss={p.PeakWorkingSet64} gc_index={gi.Index} heap={gi.HeapSizeBytes} g0={gens[0].SizeAfterBytes} g1={gens[1].SizeAfterBytes} g2={gens[2].SizeAfterBytes} loh={gens[3].SizeAfterBytes} poh={gens[4].SizeAfterBytes} " +
            $"gc_pause_ns={(long)(gi.PauseDurations[0].TotalMilliseconds * 1e6)} pause_total_ns={(long)(GC.GetTotalPauseDuration().TotalMilliseconds * 1e6)} count0={GC.CollectionCount(0)} count1={GC.CollectionCount(1)} count2={GC.CollectionCount(2)} bg_index={bg.Index} concurrent={(GCSettings.LatencyMode)} total_alloc={GC.GetTotalAllocatedBytes(false)}");
    }
}

public static class Leaks
{
    public static List<StaticLeak> Static = new();
    public static event Action? Tick;
    public static Dictionary<int, CacheEntry> Cache = new();
    public static Dictionary<int, BoundedEntry> Bounded = new();
    public static List<Timer> Timers = new();
    public static List<Churn> Held = new(); // only filled by the control that makes the harmless types leak
    static int nextKey, nextBounded, boundedOldest;

    [MethodImpl(MethodImplOptions.NoInlining)] public static void Round(int leakScale, int churn, bool hold)
    {
        for (int i = 0; i < 1000 * leakScale; i++) Static.Add(new StaticLeak());
        for (int i = 0; i < 500 * leakScale; i++) Tick += new EventSub().OnTick;
        for (int i = 0; i < 300 * leakScale; i++) Cache[nextKey++] = new CacheEntry();
        for (int i = 0; i < 50 * leakScale; i++) { var h = new TimerHolder(); Timers.Add(new Timer(_ => { }, h, 3_600_000, 3_600_000)); } // the static list keeps each timer, and the timer keeps its state
        Churn[] keep = new Churn[100];
        for (int i = 0; i < churn; i++) { var c = new Churn(); keep[i % 100] = c; if (hold) Held.Add(c); }
        for (int i = 0; i < 500; i++) { Bounded[nextBounded++] = new BoundedEntry(); if (!hold && Bounded.Count > 2000) Bounded.Remove(boundedOldest++); }
    }
}

public static class MemScenarios
{
    public static object? Sink;
    public static Small[]? SmallArrs;
    static readonly List<object> Keep = new();

    [MethodImpl(MethodImplOptions.NoInlining)] static void MakeSmall(int n) { for (int i = 0; i < n; i++) Sink = new Small(i); }
    [MethodImpl(MethodImplOptions.NoInlining)] static void MakeSmallArrays(int n) { for (int i = 0; i < n; i++) Sink = new Slot[8]; }
    [MethodImpl(MethodImplOptions.NoInlining)] static void MakeStrings(int n) { for (int i = 0; i < n; i++) Sink = new string('x', 10); }
    [MethodImpl(MethodImplOptions.NoInlining)] static void MakeGenInt(int n) { for (int i = 0; i < n; i++) Sink = new Gen<int>(); }
    [MethodImpl(MethodImplOptions.NoInlining)] static void MakeGenStr(int n) { for (int i = 0; i < n; i++) Sink = new Gen<string>(); }
    [MethodImpl(MethodImplOptions.NoInlining)] static void MakeLoh(int n) { for (int i = 0; i < n; i++) Sink = new long[12_500]; }
    [MethodImpl(MethodImplOptions.NoInlining)] static void AllocA(int n) { for (int i = 0; i < n; i++) Sink = new ByA(); }
    [MethodImpl(MethodImplOptions.NoInlining)] static void AllocB(int n) { for (int i = 0; i < n; i++) Sink = new ByB(); }
    [MethodImpl(MethodImplOptions.NoInlining)] static void ThreadWork(int n) { for (int i = 0; i < n; i++) Sink = new ThreadObj(); }

    static void Phase(string name, long expectCount, Action a)
    {
        long b0 = GC.GetAllocatedBytesForCurrentThread();
        a();
        long b1 = GC.GetAllocatedBytesForCurrentThread();
        Console.WriteLine($"RESULT phase name={name} count={expectCount} bytes_truth={b1 - b0}");
    }

    public static int Run(string sc, long n)
    {
        switch (sc)
        {
            case "alloc":
                Phase("MakeSmall", 100_000, () => MakeSmall(100_000));
                Phase("MakeSmallArrays", 10_000, () => MakeSmallArrays(10_000));
                Phase("MakeStrings", 5000, () => MakeStrings(5000));
                Phase("MakeGenInt", 20_000, () => MakeGenInt(20_000));
                Phase("MakeGenStr", 10_000, () => MakeGenStr(10_000));
                Phase("MakeLoh", 20, () => MakeLoh(20));
                Phase("AllocA", 1000, () => AllocA(1000));
                Phase("AllocB", 2000, () => AllocB(2000));
                {
                    var ts = new Thread[4]; long[] bytes = new long[4];
                    for (int k = 0; k < 4; k++) { int kk = k; ts[k] = new Thread(() => { long b0 = GC.GetAllocatedBytesForCurrentThread(); ThreadWork(25_000); bytes[kk] = GC.GetAllocatedBytesForCurrentThread() - b0; }); ts[k].Start(); }
                    foreach (var t in ts) t.Join();
                    Console.WriteLine($"RESULT phase name=ThreadWork count=100000 bytes_truth={bytes[0] + bytes[1] + bytes[2] + bytes[3]}");
                }
                Prof.MemPoint("end");
                break;
            case "live": // truth after a full GC: Small 50,000; Small[] 1,000; Gen<int> 10,000; Gen<string> 5,000; Live[]... ; strings >= 2,000; LOH byte[100000] 20
            {
                bool drop = n == 1; // control: drop everything before the snapshot
                var small = new List<Small>(); for (int i = 0; i < 50_000; i++) small.Add(new Small(i));
                var arrs = new List<Slot[]>(); for (int i = 0; i < 1_000; i++) arrs.Add(new Slot[8]);
                var strs = new List<string>(); for (int i = 0; i < 2_000; i++) strs.Add(new string('y', 10));
                var gi = new List<Gen<int>>(); for (int i = 0; i < 10_000; i++) gi.Add(new Gen<int>());
                var gs = new List<Gen<string>>(); for (int i = 0; i < 5_000; i++) gs.Add(new Gen<string>());
                var loh = new List<long[]>(); for (int i = 0; i < 20; i++) loh.Add(new long[12_500]);
                MakeSmall(100_000); // garbage
                if (drop) { small = null!; arrs = null!; strs = null!; gi = null!; gs = null!; loh = null!; }
                Prof.MemPoint("before");
                long t = Prof.Snapshot("live");
                Prof.MemPoint("after");
                GC.KeepAlive(small); GC.KeepAlive(arrs); GC.KeepAlive(strs); GC.KeepAlive(gi); GC.KeepAlive(gs); GC.KeepAlive(loh);
                break;
            }
            case "memtime":
            {
                var big = new List<byte[]>(); var pinned = new List<byte[]>();
                for (int r = 1; r <= 8; r++)
                {
                    MakeSmall(200_000);                                    // young garbage
                    big.Add(new byte[3_000_000]);                            // large object heap, kept
                    pinned.Add(GC.AllocateArray<byte>(200_000, pinned: true)); // pinned object heap, kept
                    if (r == 4) { big.RemoveRange(0, 2); }                    // some of it freed
                    Prof.MemPoint("round" + r);
                }
                GC.Collect(2, GCCollectionMode.Forced, true);
                Prof.MemPoint("final");
                Console.WriteLine($"RESULT memtime_truth big_live={big.Count} pinned_live={pinned.Count} big_bytes_each={3_000_024} pinned_each={200_024}");
                Prof.Snapshot("memtime-final");
                GC.KeepAlive(big); GC.KeepAlive(pinned);
                break;
            }
            case "leaks":
            {
                bool hold = n == 3; int scale = hold ? 1 : n >= 1000 ? 0 : (int)n; // arg 1 = normal; 1000 = control with the leaking code switched off; 2 = control with a different N; 3 = control in which the harmless types leak too
                for (int r = 1; r <= 12; r++)
                {
                    Leaks.Round(scale, 10_000, hold);
                    GC.Collect();
                    string types = r == 12 ? "StaticLeak,EventSub,CacheEntry,TimerHolder,Churn" : "";
                    Prof.Snapshot("round" + r, types);
                }
                Console.WriteLine($"RESULT leakplan rounds=12 scale={scale} StaticLeak=1000 EventSub=500 CacheEntry=300 TimerHolder=50");
                break;
            }
            case "track":
            {
                var keep = new List<Tracked>();
                for (int i = 0; i < 100_000; i++)
                {
                    var t = new Tracked(i);
                    if (i % 10 == 0) keep.Add(t);
                    if (i % 5000 == 0) GC.Collect(0);
                    if (i % 20000 == 0) GC.Collect(1);
                    Sink = new Small(i); Sink = new byte[64]; // garbage between the survivors so compaction moves them
                }
                Prof.Snapshot("track");
                Console.WriteLine($"RESULT track_truth allocated=100000 live={keep.Count}");
                GC.KeepAlive(keep);
                break;
            }
            case "fields": // field names on a known object graph: Holder.RefA/RefB/RefC/Items[i], Derived.BaseRef (inherited), Derived.DerivedRef
            {
                Roots.H = new Holder(); Roots.D = new Derived();
                Prof.Snapshot("fields", "TA,TB,TC,TD,Derived");
                break;
            }
            case "bgcheck": // does a background (concurrent) GC still happen? one is requested; the answer is read back from the runtime
            {
                var keep = new List<byte[]>(); for (int i = 0; i < 50; i++) keep.Add(new byte[200_000]);
                for (int round = 0; round < 5; round++) { GC.Collect(2, GCCollectionMode.Forced, blocking: false); Thread.Sleep(150); }
                var bg = GC.GetGCMemoryInfo(GCKind.Background); var any = GC.GetGCMemoryInfo(GCKind.Any);
                Console.WriteLine($"RESULT bgcheck background_gcs_seen={(bg.Index > 0 ? 1 : 0)} bg_index={bg.Index} bg_concurrent={bg.Concurrent} last_concurrent={any.Concurrent} count2={GC.CollectionCount(2)}");
                GC.KeepAlive(keep);
                break;
            }
            case "allocloop": // cost of allocation tracking: n allocations, loop wall printed
            {
                long t0 = Stopwatch.GetTimestamp();
                MakeSmall((int)n);
                long ns = Stopwatch.GetTimestamp() - t0;
                var bg = GC.GetGCMemoryInfo(GCKind.Background);
                Console.WriteLine($"RESULT batch Alloc calls={n} wall_ns={ns} gen0={GC.CollectionCount(0)} gen2={GC.CollectionCount(2)} bg_index={bg.Index}");
                break;
            }
            case "heapcost": // n live objects, then one snapshot; also a plain GC.Collect for comparison
            {
                var live = new Live[n]; for (long i = 0; i < n; i++) live[i] = new Live();
                GC.Collect(); // settle
                var p = Process.GetCurrentProcess();
                long rss0 = p.WorkingSet64; p.Refresh();
                long t0 = Stopwatch.GetTimestamp(); GC.Collect(2, GCCollectionMode.Forced, true); long plain = Stopwatch.GetTimestamp() - t0;
                var gi = GC.GetGCMemoryInfo(GCKind.Any); long plainPause = (long)(gi.PauseDurations[0].TotalMilliseconds * 1e6);
                long snap = Environment.GetEnvironmentVariable("NOSNAP") != null ? -1 : Prof.Snapshot("heapcost", "");
                p.Refresh();
                Console.WriteLine($"RESULT heapcost live={n} plain_gc_wall_ns={plain} plain_gc_pause_ns={plainPause} snapshot_wall_ns={snap} rss_before={rss0} peak_rss_after={p.PeakWorkingSet64} rss_after={p.WorkingSet64}");
                GC.KeepAlive(live);
                break;
            }
            default: return -1;
        }
        Console.WriteLine($"sample done {sc}");
        return 0;
    }
}
