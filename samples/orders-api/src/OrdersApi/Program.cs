using Microsoft.AspNetCore.Authentication.JwtBearer;
using Microsoft.EntityFrameworkCore;
using OrdersApi.Abstractions;
using OrdersApi.Domain;
using OrdersApi.Infrastructure;
using OrdersApi.Infrastructure.Persistence;
using OrdersApi.Services;

var builder = WebApplication.CreateBuilder(args);
var configuration = builder.Configuration;

builder.Services.AddControllers();
builder.Services.AddProblemDetails();
builder.Services.AddAuthentication(JwtBearerDefaults.AuthenticationScheme).AddJwtBearer();
builder.Services.AddAuthorization();

builder.Services.AddDbContext<OrdersDbContext>(options => options.UseInMemoryDatabase("orders"));
builder.Services.AddScoped<IOrderRepository, OrderRepository>();
builder.Services.AddScoped<ICustomerRepository, CustomerRepository>();

builder.Services.AddSingleton<IClock, SystemClock>();
builder.Services.AddSingleton<IFileStore>(_ => new LocalFileStore("outbox"));
builder.Services.AddSingleton<IEmailSender, PickupFolderEmailSender>();
builder.Services.AddSingleton<IFeatureFlags, ConfiguredFeatureFlags>();
builder.Services.AddSingleton<IWarehouse, WarehouseClient>();

builder.Services.AddHttpClient<IPaymentGateway, PaymentGateway>(http => Configure(http, "Payments"));
builder.Services.AddHttpClient<ITaxRates, TaxRatesClient>(http => Configure(http, "TaxRates"));
builder.Services.AddHttpClient<InvoiceUploader>(http => Configure(http, "Invoices"));

builder.Services.Configure<ShippingOptions>(configuration.GetSection("Shipping"));
builder.Services.AddScoped<OrderService>();
builder.Services.AddScoped<CustomerService>();
builder.Services.AddScoped<PaymentService>();
builder.Services.AddScoped<PricingService>();
builder.Services.AddScoped<ShippingCalculator>();
builder.Services.AddScoped<OrderReportService>();

var app = builder.Build();
app.UseExceptionHandler();
app.UseAuthentication();
app.UseAuthorization();
app.MapControllers();
app.Run();

void Configure(HttpClient http, string section)
{
    http.BaseAddress = new Uri(configuration[$"{section}:BaseUrl"]!);
    http.Timeout = TimeSpan.FromSeconds(10);
}
