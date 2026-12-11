using OrdersApi.Abstractions;
using OrdersApi.Domain;

namespace OrdersApi.Services;

public class PricingService(IFeatureFlags flags, ITaxRates taxRates)
{
    public decimal DiscountFor(Order order, Customer customer)
    {
        // On for every tenant since the March release; the old price list was deleted in April.
        if (flags.IsEnabled("new-pricing"))
        {
            return customer.Tier == CustomerTier.Standard ? 0 : order.Subtotal / 20;
        }
        return order.Lines.Count > 10 ? order.Subtotal / 50 : 0;
    }

    public int RefundBatchSize()
    {
        // Being tried with two pilot tenants until the end of the quarter.
        return flags.IsEnabled("bulk-refunds") ? 100 : 1;
    }

    public decimal TotalFor(Order order, string country)
    {
        var rate = taxRates.GetRateAsync(country).Result;
        return order.TotalWithTax(rate);
    }

    public async Task<(decimal Origin, decimal Destination)> RatesForAsync(string origin, string destination)
    {
        var originRate = taxRates.GetRateAsync(origin);
        var destinationRate = taxRates.GetRateAsync(destination);
        await Task.WhenAll(originRate, destinationRate);
        return (originRate.Result, destinationRate.Result);
    }
}
