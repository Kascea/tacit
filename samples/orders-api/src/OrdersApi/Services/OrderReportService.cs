using System.Globalization;
using Microsoft.EntityFrameworkCore;
using OrdersApi.Abstractions;

namespace OrdersApi.Services;

public class OrderReportService(IOrderRepository orders, IEmailSender email)
{
    public async Task ExportCsvAsync(Guid tenantId, string path)
    {
        var writer = new StreamWriter(path);
        await writer.WriteLineAsync("Order,Placed,Subtotal");
        foreach (var order in await orders.ListAsync(tenantId, 0, 1000))
        {
            var subtotal = order.Subtotal.ToString(CultureInfo.InvariantCulture);
            await writer.WriteLineAsync($"{order.Id},{order.PlacedAt:O},{subtotal}");
        }
        await writer.FlushAsync();
    }

    public async Task ExportSkusAsync(Guid tenantId, string path)
    {
        await using var writer = new StreamWriter(path);
        var page = await orders.ListAsync(tenantId, 0, 1000);
        foreach (var sku in page.SelectMany(order => order.Lines).Select(line => line.Sku).Distinct())
        {
            await writer.WriteLineAsync(sku);
        }
    }

    public async Task EmailWeeklyDigestAsync(Guid tenantId, string recipient)
    {
        var page = await orders.ListAsync(tenantId, 0, 1000);
        await email.SendAsync(recipient, "Weekly orders", $"You received {page.Count} orders.");
    }

    public async Task DeleteOldOrdersAsync(Guid tenantId)
    {
        var cutoff = DateTimeOffset.UtcNow.AddYears(-7);
        var old = await orders.Table
            .Where(order => order.TenantId == tenantId && order.PlacedAt < cutoff)
            .ToListAsync();
        orders.Table.RemoveRange(old);
        await orders.SaveChangesAsync();
    }
}
