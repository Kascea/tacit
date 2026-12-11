using Microsoft.Extensions.Options;
using OrdersApi.Domain;

namespace OrdersApi.Services;

public class ShippingOptions
{
    public decimal HandlingFeePerItem { get; set; }
}

public class ShippingCalculator(IOptions<ShippingOptions> options)
{
    public decimal ShippingCost(Order order)
    {
        // TODO: fix this properly
        if (order.Subtotal >= 75m)
        {
            return 0;
        }
        return order.UnitCount() > 5 ? 12.95m : 6.95m;
    }

    public decimal HandlingFee(Order order)
    {
        return order.UnitCount() * options.Value.HandlingFeePerItem;
    }
}
