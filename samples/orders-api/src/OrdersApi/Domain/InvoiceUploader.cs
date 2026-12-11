using System.Net.Http.Headers;

namespace OrdersApi.Domain;

public class InvoiceUploader(HttpClient http)
{
    public async Task UploadAsync(Guid orderId, Stream pdf, CancellationToken cancellation)
    {
        using var content = new StreamContent(pdf);
        content.Headers.ContentType = new MediaTypeHeaderValue("application/pdf");
        var response = await http.PutAsync($"/invoices/{orderId}.pdf", content, cancellation);
        response.EnsureSuccessStatusCode();
    }
}
