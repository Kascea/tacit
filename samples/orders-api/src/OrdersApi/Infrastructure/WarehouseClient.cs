using System.Net.Sockets;
using OrdersApi.Abstractions;

namespace OrdersApi.Infrastructure;

public class WarehouseClient(IConfiguration configuration) : IWarehouse
{
    private readonly string host = configuration["Warehouse:Host"]!;
    private readonly int port = configuration.GetValue<int>("Warehouse:Port");

    public async Task<string?> ReserveAsync(string sku, int quantity)
    {
        using var client = new TcpClient();
        await client.ConnectAsync(host, port);
        await using var stream = client.GetStream();
        await using var writer = new StreamWriter(stream) { AutoFlush = true };
        await writer.WriteLineAsync($"RESERVE {sku} {quantity}");
        using var reader = new StreamReader(stream);
        return await reader.ReadLineAsync();
    }

    public async Task<string?> ReleaseAsync(string sku, int quantity)
    {
        using var deadline = new CancellationTokenSource(TimeSpan.FromSeconds(5));
        using var client = new TcpClient();
        await client.ConnectAsync(host, port, deadline.Token);
        await using var stream = client.GetStream();
        await using var writer = new StreamWriter(stream) { AutoFlush = true };
        await writer.WriteLineAsync($"RELEASE {sku} {quantity}".AsMemory(), deadline.Token);
        using var reader = new StreamReader(stream);
        return await reader.ReadLineAsync(deadline.Token);
    }
}
